//! LIC-3: the Windows program needs only DLLs that are part of Windows.
//!
//! OpenStation for Windows is one file that starts on a clean Windows 10 or
//! 11 PC with nothing installed beside it (docs/decisions.md, 2026-12-15).
//! That holds for every build chain only while each DLL named in the
//! program's import tables is one Windows itself ships: no Visual C++
//! Redistributable, and no run-time DLL of a MinGW tool chain (libunwind,
//! libc++, winpthreads, libgcc). This test reads the import tables of the
//! program cargo has just built for the target under test and checks every
//! name, so it guards the Microsoft-library build
//! (`x86_64-pc-windows-msvc`) and the LLVM/MinGW build
//! (`x86_64-pc-windows-gnullvm`, docs/plan/licences.md "LIC-3") alike.

#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

/// DLLs of Windows 10 and 11 that the program may import.
///
/// The list is every DLL seen in the import tables of the two builds on
/// 2026-12-23 (the Microsoft-library build and the LLVM/MinGW build); API
/// sets are listed apart, below. On the Windows 11 PC they were checked on,
/// each file is in the Windows system folder and carries the product name
/// "Microsoft Windows Operating System" in its version resource.
///
/// A new name is added here only after the same check: the DLL comes with
/// Windows 10 and 11 themselves, not with an installer OpenStation would
/// have to ship or ask for.
const WINDOWS_DLLS: &[&str] = &[
    "advapi32.dll",
    "bcryptprimitives.dll",
    "combase.dll",
    "dwmapi.dll",
    "dxgi.dll",
    "gdi32.dll",
    "imm32.dll",
    "kernel32.dll",
    "ntdll.dll",
    "ole32.dll",
    "oleaut32.dll",
    "opengl32.dll",
    "setupapi.dll",
    "shell32.dll",
    "uiautomationcore.dll",
    "user32.dll",
    "uxtheme.dll",
    "winhttp.dll",
    "ws2_32.dll",
];

/// API sets of Windows 10 and 11 that the program may import.
///
/// An API set is a name that Windows resolves to one of its own DLLs when
/// the program starts. The name alone says nothing about which Windows has
/// it: "Don't infer availability from the prefix"
/// (https://learn.microsoft.com/en-us/windows/win32/apiindex/windows-apisets),
/// and a set can be missing on an older Windows or on one edition. So every
/// set is listed by its full name, version included, and a new one is
/// looked at before it is added, like a new DLL above.
///
/// The list is every API set seen in the import tables of the two builds on
/// 2026-12-23:
/// - `core-synch-l1-2-0` (both builds; Rust's standard library takes
///   `WaitOnAddress`, `WakeByAddressAll` and `WakeByAddressSingle` from it).
///   Microsoft's page for `WaitOnAddress` names Windows 8 as the minimum
///   supported client and `API-MS-Win-Core-Synch-l1-2-0.dll` as the DLL
///   (https://learn.microsoft.com/en-us/windows/win32/api/synchapi/nf-synchapi-waitonaddress).
/// - the ten `crt` sets (the LLVM/MinGW build only): the Universal C
///   Runtime, each in the first version of its contract. "The Universal CRT
///   (UCRT) is a Microsoft Windows operating system component. It's
///   included as part of the operating system in Windows 10 or later"
///   (https://learn.microsoft.com/en-us/cpp/windows/universal-crt-deployment).
///
/// On the Windows 11 PC they were checked on, each of the eleven has a stub
/// file in the system folder's `downlevel` folder with the product name
/// "Microsoft Windows Operating System".
const WINDOWS_API_SETS: &[&str] = &[
    "api-ms-win-core-synch-l1-2-0.dll",
    "api-ms-win-crt-convert-l1-1-0.dll",
    "api-ms-win-crt-environment-l1-1-0.dll",
    "api-ms-win-crt-filesystem-l1-1-0.dll",
    "api-ms-win-crt-heap-l1-1-0.dll",
    "api-ms-win-crt-locale-l1-1-0.dll",
    "api-ms-win-crt-math-l1-1-0.dll",
    "api-ms-win-crt-private-l1-1-0.dll",
    "api-ms-win-crt-runtime-l1-1-0.dll",
    "api-ms-win-crt-stdio-l1-1-0.dll",
    "api-ms-win-crt-string-l1-1-0.dll",
];

/// Run-time DLLs that are NOT part of Windows, each with what to do about
/// it. They get their own message because they are the likely mistakes.
const FOREIGN_RUNTIMES: &[(&str, &str)] = &[
    (
        "vcruntime",
        "it belongs to the Visual C++ Redistributable; link the C runtime statically \
         (`-C target-feature=+crt-static` in .cargo/config.toml)",
    ),
    (
        "msvcp1",
        "it belongs to the Visual C++ Redistributable; no C++ code may be linked dynamically",
    ),
    (
        "ucrtbased",
        "it is the debug C runtime of a developer's tools, which Windows does not ship; build \
         without the debug C runtime",
    ),
    (
        "libunwind",
        "it belongs to the LLVM/MinGW tool chain; the unwinder must be linked statically",
    ),
    (
        "libc++",
        "it belongs to the LLVM/MinGW tool chain; no C++ code may be linked dynamically",
    ),
    (
        "libstdc++",
        "it belongs to the GNU tool chain; no C++ code may be linked dynamically",
    ),
    (
        "libwinpthread",
        "it belongs to the MinGW tool chain; winpthreads must not be linked dynamically",
    ),
    (
        "libgcc_s",
        "it belongs to the GNU tool chain; libgcc must be linked statically",
    ),
];

/// Whether Windows itself ships `dll`. The error says what to do.
fn check_dll(dll: &str) -> Result<(), String> {
    let name = dll.to_ascii_lowercase();
    if WINDOWS_DLLS.contains(&name.as_str()) || WINDOWS_API_SETS.contains(&name.as_str()) {
        return Ok(());
    }
    if let Some((_, why)) = FOREIGN_RUNTIMES.iter().find(|(p, _)| name.starts_with(p)) {
        return Err(format!("{dll} is not part of Windows: {why}"));
    }
    // An API set that is not in the list: its prefix does not say which
    // Windows has it, so it is looked at like any other new name.
    if name.starts_with("api-") || name.starts_with("ext-") {
        return Err(format!(
            "{dll} is an API set that is not in the list; a Windows that lacks it does not \
             start the program. If every edition of Windows 10 and 11 has this set in this \
             version, add it to WINDOWS_API_SETS in \
             crates/openstation-app/tests/windows_imports.rs, otherwise remove the dependency \
             that imports it"
        ));
    }
    Err(format!(
        "{dll} is not in the list of Windows' own DLLs; if Windows 10 and 11 ship it, add it to \
         WINDOWS_DLLS in crates/openstation-app/tests/windows_imports.rs, otherwise remove the \
         dependency that imports it"
    ))
}

/// Every problem among `dlls`, one line each; empty when all are fine.
fn problems(dlls: &[String]) -> Vec<String> {
    dlls.iter().filter_map(|d| check_dll(d).err()).collect()
}

fn bytes_at<'a>(pe: &'a [u8], at: usize, len: usize, what: &str) -> Result<&'a [u8], String> {
    at.checked_add(len)
        .and_then(|end| pe.get(at..end))
        .ok_or_else(|| format!("not a complete program file: it ends inside {what}"))
}

fn u16_at(pe: &[u8], at: usize, what: &str) -> Result<usize, String> {
    let b = bytes_at(pe, at, 2, what)?;
    Ok(usize::from(u16::from_le_bytes([b[0], b[1]])))
}

fn u32_at(pe: &[u8], at: usize, what: &str) -> Result<usize, String> {
    let b = bytes_at(pe, at, 4, what)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
}

/// Where the COFF header starts, after the DOS stub's "MZ" and the
/// "PE\0\0" signature it points to (Microsoft PE format).
fn coff_at(bytes: &[u8]) -> Result<usize, String> {
    if bytes_at(bytes, 0, 2, "the DOS header")? != b"MZ" {
        return Err("not a Windows program: it does not start with MZ".to_owned());
    }
    let pe = u32_at(bytes, 0x3C, "the DOS header")?;
    if bytes_at(bytes, pe, 4, "the PE signature")? != b"PE\0\0" {
        return Err("not a Windows program: the PE signature is missing".to_owned());
    }
    Ok(pe + 4)
}

/// One section of the file: where its bytes sit in memory and in the file.
struct Section {
    rva: usize,
    size: usize,
    file_at: usize,
}

/// The parts of a PE file's headers this test needs.
struct Pe<'a> {
    bytes: &'a [u8],
    sections: Vec<Section>,
    /// The data directories as (address in memory, size).
    dirs: Vec<(usize, usize)>,
}

impl<'a> Pe<'a> {
    /// Reads the headers (Microsoft PE format: DOS stub, "PE\0\0", COFF
    /// header, optional header with its data directories, section table).
    fn read(bytes: &'a [u8]) -> Result<Self, String> {
        let coff = coff_at(bytes)?;
        let section_count = u16_at(bytes, coff + 2, "the COFF header")?;
        let optional_size = u16_at(bytes, coff + 16, "the COFF header")?;
        let optional = coff + 20;
        // 0x10B is the 32-bit optional header, 0x20B the 64-bit one; they
        // differ in where the data directories start.
        let dir_count_at = match u16_at(bytes, optional, "the optional header")? {
            0x10B => optional + 92,
            0x20B => optional + 108,
            other => return Err(format!("unknown optional header kind 0x{other:X}")),
        };
        let dir_count = u32_at(bytes, dir_count_at, "the optional header")?.min(16);
        let mut dirs = Vec::new();
        for i in 0..dir_count {
            let at = dir_count_at + 4 + i * 8;
            dirs.push((
                u32_at(bytes, at, "the data directories")?,
                u32_at(bytes, at + 4, "the data directories")?,
            ));
        }
        let table = optional + optional_size;
        let mut sections = Vec::new();
        for i in 0..section_count {
            let at = table + i * 40;
            let virtual_size = u32_at(bytes, at + 8, "the section table")?;
            let raw_size = u32_at(bytes, at + 16, "the section table")?;
            sections.push(Section {
                rva: u32_at(bytes, at + 12, "the section table")?,
                size: virtual_size.max(raw_size),
                file_at: u32_at(bytes, at + 20, "the section table")?,
            });
        }
        Ok(Self {
            bytes,
            sections,
            dirs,
        })
    }

    /// The file position of an address in memory.
    fn file_pos(&self, rva: usize, what: &str) -> Result<usize, String> {
        self.sections
            .iter()
            .find(|s| rva >= s.rva && rva - s.rva < s.size)
            .map(|s| s.file_at + (rva - s.rva))
            .ok_or_else(|| format!("{what} points outside every section (0x{rva:X})"))
    }

    /// The zero-terminated name at an address in memory.
    fn name_at(&self, rva: usize, what: &str) -> Result<String, String> {
        let at = self.file_pos(rva, what)?;
        let rest = self
            .bytes
            .get(at..)
            .ok_or_else(|| format!("{what} points past the end of the file"))?;
        let len = rest
            .iter()
            .position(|b| *b == 0)
            .ok_or_else(|| format!("{what} is not terminated"))?;
        Ok(String::from_utf8_lossy(&rest[..len]).into_owned())
    }

    /// The DLL names of one table of fixed-size entries that ends with an
    /// all-zero entry: data directory `dir`, entries of `entry` bytes, the
    /// name's address `name_at` bytes into each.
    fn table_names(
        &self,
        dir: usize,
        entry: usize,
        name_at: usize,
        what: &str,
    ) -> Result<Vec<String>, String> {
        let Some(&(rva, size)) = self.dirs.get(dir) else {
            return Ok(Vec::new());
        };
        if rva == 0 || size == 0 {
            return Ok(Vec::new());
        }
        let mut at = self.file_pos(rva, what)?;
        let mut names = Vec::new();
        loop {
            let row = bytes_at(self.bytes, at, entry, what)?;
            if row.iter().all(|b| *b == 0) {
                return Ok(names);
            }
            let name_rva = u32_at(self.bytes, at + name_at, what)?;
            names.push(self.name_at(name_rva, what)?);
            at += entry;
        }
    }
}

/// The DLLs a Windows program names in its import table (loaded when the
/// program starts) and its delay-load table (loaded at first use).
fn imported_dlls(pe: &[u8]) -> Result<Vec<String>, String> {
    let pe = Pe::read(pe)?;
    // Data directory 1 is the import table (20-byte entries, name at 12);
    // directory 13 the delay-load table (32-byte entries, name at 4, after
    // the attributes word).
    let mut names = pe.table_names(1, 20, 12, "the import table")?;
    names.extend(pe.table_names(13, 32, 4, "the delay-load table")?);
    Ok(names)
}

/// `IMAGE_SUBSYSTEM_WINDOWS_GUI`: "The Windows graphical user interface
/// (GUI) subsystem" (Microsoft's PE format page, "Windows Subsystem").
const SUBSYSTEM_GUI: usize = 2;
/// `IMAGE_SUBSYSTEM_WINDOWS_CUI`: "The Windows character subsystem".
const SUBSYSTEM_CONSOLE: usize = 3;

/// The subsystem a program file asks for: the optional header's
/// `Subsystem` field, "68/68 | 2 | Subsystem" (offset in PE32 / PE32+,
/// size; Microsoft's PE format page). Read on its own, after the headers
/// before it, so a file that ends inside the field is an error of its own.
fn subsystem(bytes: &[u8]) -> Result<usize, String> {
    let optional = coff_at(bytes)? + 20;
    u16_at(
        bytes,
        optional + 68,
        "the optional header's Subsystem field",
    )
}

/// The position of data directory `index` in a [`tiny_program`] file.
const fn tiny_dir_at(index: usize) -> usize {
    0x44 + 20 + 112 + index * 8
}

/// A smallest 64-bit program file whose import table names `dlls` and whose
/// delay-load table names `delayed` (no such table when that is empty), to
/// test the reader and the rule without building a second program.
fn tiny_program(dlls: &[&str], delayed: &[&str]) -> Vec<u8> {
    const HEADERS: usize = 0x200;
    const RVA: usize = 0x1000;
    // One section: the import table, the delay-load table, then the names.
    let import_len = (dlls.len() + 1) * 20;
    let delay_len = if delayed.is_empty() {
        0
    } else {
        (delayed.len() + 1) * 32
    };
    let mut section = vec![0u8; import_len + delay_len];
    for (i, dll) in dlls.iter().enumerate() {
        let name_rva = (RVA + section.len()) as u32;
        section[i * 20 + 12..i * 20 + 16].copy_from_slice(&name_rva.to_le_bytes());
        section.extend_from_slice(dll.as_bytes());
        section.push(0);
    }
    for (i, dll) in delayed.iter().enumerate() {
        let row = import_len + i * 32;
        let name_rva = (RVA + section.len()) as u32;
        // The attributes word (1: the addresses are relative to the image),
        // the name, then six more words: the module handle, the address
        // tables and the time stamp. Those hold an address inside the
        // section that is not a name, as a linker's would.
        section[row..row + 4].copy_from_slice(&1u32.to_le_bytes());
        section[row + 4..row + 8].copy_from_slice(&name_rva.to_le_bytes());
        for word in 2..8 {
            let at = row + word * 4;
            section[at..at + 4].copy_from_slice(&(RVA as u32).to_le_bytes());
        }
        section.extend_from_slice(dll.as_bytes());
        section.push(0);
    }
    let mut f = vec![0u8; HEADERS];
    f[..2].copy_from_slice(b"MZ");
    f[0x3C..0x40].copy_from_slice(&0x40u32.to_le_bytes());
    f[0x40..0x44].copy_from_slice(b"PE\0\0");
    let coff = 0x44;
    f[coff + 2..coff + 4].copy_from_slice(&1u16.to_le_bytes()); // one section
    f[coff + 16..coff + 18].copy_from_slice(&240u16.to_le_bytes()); // optional header size
    let optional = coff + 20;
    f[optional..optional + 2].copy_from_slice(&0x20Bu16.to_le_bytes());
    f[optional + 108..optional + 112].copy_from_slice(&16u32.to_le_bytes());
    let import_dir = tiny_dir_at(1);
    f[import_dir..import_dir + 4].copy_from_slice(&(RVA as u32).to_le_bytes());
    f[import_dir + 4..import_dir + 8].copy_from_slice(&(import_len as u32).to_le_bytes());
    if !delayed.is_empty() {
        let delay_dir = tiny_dir_at(13);
        f[delay_dir..delay_dir + 4].copy_from_slice(&((RVA + import_len) as u32).to_le_bytes());
        f[delay_dir + 4..delay_dir + 8].copy_from_slice(&(delay_len as u32).to_le_bytes());
    }
    let table = optional + 240;
    f[table + 8..table + 12].copy_from_slice(&(section.len() as u32).to_le_bytes());
    f[table + 12..table + 16].copy_from_slice(&(RVA as u32).to_le_bytes());
    f[table + 16..table + 20].copy_from_slice(&(section.len() as u32).to_le_bytes());
    f[table + 20..table + 24].copy_from_slice(&(HEADERS as u32).to_le_bytes());
    f.extend_from_slice(&section);
    f
}

#[test]
fn the_program_imports_only_dlls_that_are_part_of_windows() {
    let exe = env!("CARGO_BIN_EXE_openstation-app");
    let bytes = std::fs::read(exe).unwrap_or_else(|e| panic!("{exe}: {e}"));
    let dlls = imported_dlls(&bytes).unwrap_or_else(|e| panic!("{exe}: {e}"));
    // Every Windows program imports kernel32; an empty or tiny list would
    // mean the reader looked in the wrong place, not that all is well.
    assert!(
        dlls.iter().any(|d| d.eq_ignore_ascii_case("kernel32.dll")),
        "the import table of {exe} was not read: {dlls:?}"
    );
    let found = problems(&dlls);
    assert!(
        found.is_empty(),
        "the program imports DLLs that are not known to be part of Windows:\n  {}\nall imports: \
         {dlls:?}",
        found.join("\n  ")
    );
}

#[test]
fn the_reader_lists_the_import_table_of_a_program_file() {
    let file = tiny_program(
        &[
            "KERNEL32.dll",
            "api-ms-win-crt-heap-l1-1-0.dll",
            "USER32.dll",
        ],
        &[],
    );
    assert_eq!(
        imported_dlls(&file).unwrap(),
        [
            "KERNEL32.dll",
            "api-ms-win-crt-heap-l1-1-0.dll",
            "USER32.dll"
        ]
    );
    assert!(problems(&imported_dlls(&file).unwrap()).is_empty());
}

/// DLLs loaded at first use are in a table of their own, with entries of
/// another size and the name at another place; they are listed after the
/// import table's.
#[test]
fn the_reader_lists_the_delay_load_table_too() {
    let file = tiny_program(
        &["KERNEL32.dll", "USER32.dll"],
        &["WINHTTP.dll", "ole32.dll", "dwmapi.dll"],
    );
    let dlls = imported_dlls(&file).unwrap();
    assert_eq!(
        dlls,
        [
            "KERNEL32.dll",
            "USER32.dll",
            "WINHTTP.dll",
            "ole32.dll",
            "dwmapi.dll"
        ]
    );
    assert!(problems(&dlls).is_empty());
    // A tool-chain DLL that is only delay-loaded is refused all the same.
    let file = tiny_program(&["KERNEL32.dll"], &["USER32.dll", "libunwind.dll"]);
    let found = problems(&imported_dlls(&file).unwrap());
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].contains("libunwind.dll") && found[0].contains("not part of Windows"),
        "{found:?}"
    );
    // A delay-load table that is cut, or points nowhere, is an error.
    let whole = tiny_program(&["KERNEL32.dll"], &["USER32.dll"]);
    let e = imported_dlls(&whole[..whole.len() - 4]).unwrap_err();
    assert!(e.contains("the delay-load table"), "{e}");
    let mut lost = whole.clone();
    let delay_dir = tiny_dir_at(13);
    lost[delay_dir..delay_dir + 4].copy_from_slice(&0x9000u32.to_le_bytes());
    let e = imported_dlls(&lost).unwrap_err();
    assert!(
        e.contains("the delay-load table") && e.contains("outside every section"),
        "{e}"
    );
}

/// An API set passes by its full name only. The prefix says nothing about
/// which Windows has the set, so one nobody has looked at is refused: an
/// extension set, a set of another family, and a later version of a listed
/// set.
#[test]
fn an_api_set_that_is_not_in_the_list_is_refused() {
    for dll in [
        "api-ms-win-core-synch-l1-2-0.dll",
        "API-MS-Win-Core-Synch-l1-2-0.dll",
        "api-ms-win-crt-math-l1-1-0.dll",
    ] {
        assert_eq!(check_dll(dll), Ok(()), "{dll}");
    }
    for dll in [
        "ext-ms-win-ntuser-window-l1-1-0.dll",
        "api-ms-win-core-path-l1-1-0.dll",
        "api-ms-win-crt-time-l1-1-0.dll",
        "api-ms-win-crt-heap-l1-2-0.dll",
        "api-ms-win-core-synch-l1-2-1.dll",
    ] {
        let e = check_dll(dll).unwrap_err();
        assert!(
            e.contains(dll) && e.contains("API set") && e.contains("WINDOWS_API_SETS"),
            "{e}"
        );
    }
    let file = tiny_program(
        &["KERNEL32.dll", "ext-ms-win-ntuser-window-l1-1-0.dll"],
        &["api-ms-win-core-path-l1-1-0.dll"],
    );
    let found = problems(&imported_dlls(&file).unwrap());
    assert_eq!(found.len(), 2, "{found:?}");
}

/// The rule can fail: a program that needs a run-time DLL of its build
/// chain is refused, with the DLL's name and the way out in the message.
#[test]
fn a_program_that_needs_a_tool_chain_dll_is_refused() {
    let file = tiny_program(&["KERNEL32.dll", "libunwind.dll", "VCRUNTIME140.dll"], &[]);
    let found = problems(&imported_dlls(&file).unwrap());
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(
        found[0].contains("libunwind.dll") && found[0].contains("linked statically"),
        "{found:?}"
    );
    assert!(
        found[1].contains("VCRUNTIME140.dll") && found[1].contains("crt-static"),
        "{found:?}"
    );
    for dll in [
        "VCRUNTIME140_1.dll",
        "MSVCP140.dll",
        "ucrtbased.dll",
        "libc++.dll",
        "libstdc++-6.dll",
        "libwinpthread-1.dll",
        "libgcc_s_seh-1.dll",
    ] {
        let e = check_dll(dll).unwrap_err();
        assert!(e.contains(dll) && e.contains("not part of Windows"), "{e}");
    }
    // A name nobody has looked at is refused too, and the message says
    // where the list is.
    let e = check_dll("somevendor.dll").unwrap_err();
    assert!(
        e.contains("somevendor.dll") && e.contains("WINDOWS_DLLS"),
        "{e}"
    );
}

#[test]
fn a_damaged_program_file_is_an_error_not_a_pass() {
    assert!(imported_dlls(b"").unwrap_err().contains("ends inside"));
    assert!(imported_dlls(b"not a program").unwrap_err().contains("MZ"));
    let whole = tiny_program(&["KERNEL32.dll"], &[]);
    // Cut inside the import table: the names are gone.
    let cut = &whole[..whole.len() - 6];
    let e = imported_dlls(cut).unwrap_err();
    assert!(e.contains("the import table"), "{e}");
    // The table points at a place no section holds.
    let mut lost = whole.clone();
    let import_dir = tiny_dir_at(1);
    lost[import_dir..import_dir + 4].copy_from_slice(&0x9000u32.to_le_bytes());
    let e = imported_dlls(&lost).unwrap_err();
    assert!(e.contains("outside every section"), "{e}");
}

/// The optimized program opens no console window (the GUI subsystem); the
/// debug build keeps its console for developers (`windows_subsystem` in
/// main.rs, docs/decisions.md, package REL-b1a). This test is built with
/// the same profile as the program it reads, so `cargo test` checks the
/// debug build and `cargo test --release` the optimized one. CI's test
/// runs are debug builds, so the optimized half runs only in a release
/// test run (the release workflow's Windows job, REL-b1b/REL-b3); the
/// attribute itself is checked in every build by
/// [`the_optimized_program_asks_for_the_gui_subsystem`].
#[test]
fn the_program_has_the_subsystem_of_its_build() {
    let exe = env!("CARGO_BIN_EXE_openstation-app");
    let bytes = std::fs::read(exe).unwrap_or_else(|e| panic!("{exe}: {e}"));
    let found = subsystem(&bytes).unwrap_or_else(|e| panic!("{exe}: {e}"));
    let (want, what) = if cfg!(debug_assertions) {
        (SUBSYSTEM_CONSOLE, "the console subsystem (a debug build)")
    } else {
        (SUBSYSTEM_GUI, "the GUI subsystem (an optimized build)")
    };
    assert_eq!(found, want, "{exe} should ask for {what}");
}

/// The attribute that makes the optimized Windows program a GUI program is
/// in main.rs as decided (docs/decisions.md, package REL-b1a), checked in
/// the debug builds CI tests too: removing it, or giving it to the debug
/// build, fails here.
#[test]
fn the_optimized_program_asks_for_the_gui_subsystem() {
    let main = include_str!("../src/main.rs");
    let attribute =
        "#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = \"windows\")]";
    assert_eq!(
        main.lines().filter(|l| l.trim() == attribute).count(),
        1,
        "main.rs should carry, once, the line {attribute}"
    );
    assert!(
        !main.lines().any(|l| {
            let l = l.trim();
            l.contains("windows_subsystem") && !l.starts_with("//") && l != attribute
        }),
        "main.rs names windows_subsystem other than in {attribute}"
    );
}

/// The subsystem is read from its place in the optional header, and a file
/// that ends inside that field is an error naming it (not a panic and not
/// an error found earlier in the headers).
#[test]
fn the_reader_finds_the_subsystem_field() {
    let mut file = tiny_program(&["KERNEL32.dll"], &[]);
    let at = 0x44 + 20 + 68;
    file[at..at + 2].copy_from_slice(&2u16.to_le_bytes());
    assert_eq!(subsystem(&file).unwrap(), SUBSYSTEM_GUI);
    file[at..at + 2].copy_from_slice(&3u16.to_le_bytes());
    assert_eq!(subsystem(&file).unwrap(), SUBSYSTEM_CONSOLE);
    // Cut one byte into the field: the headers before it are whole.
    let e = subsystem(&file[..=at]).unwrap_err();
    assert!(e.contains("the optional header's Subsystem field"), "{e}");
    let e = subsystem(&file[..at]).unwrap_err();
    assert!(e.contains("the optional header's Subsystem field"), "{e}");
    assert!(subsystem(b"MZ").is_err());
}
