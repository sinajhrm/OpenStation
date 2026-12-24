# Free for commercial use - licence audit and brief

**Packages:** LIC-1, LIC-2, LIC-3 (only if asked), LIC-4 (only if asked) - **Researched and checked:** 2026-12-23

## The rule

The owner decided on 2026-12-23 that OpenStation must never bring a licensing cost. Everything used to create it must be free for commercial use, or written by the project. That covers code linked into the program, data and fonts compiled into it, and the tools, SDKs and libraries the build needs. The project's list of licences is MIT, Apache-2.0, BSD, ISC and Zlib (docs/conventions.md). Two exceptions are recorded (docs/decisions.md, "User decisions on the plan - 2026-12-23"): the fonts and Unicode data the UI library ships (OFL-1.1, Ubuntu Font Licence 1.0, Unicode-3.0), and `libfuzzer-sys` for fuzz targets that run only in CI.

This brief reports what the licence texts say and where a person has to decide. It is not legal advice.

## What was checked

- **Crates.** `cargo metadata --format-version 1 --offline` at the repository root, and `cargo tree --workspace --offline -e normal,no-proc-macro --prefix none --target <triple>` for x86_64-pc-windows-msvc, x86_64-unknown-linux-gnu and aarch64-apple-darwin, with the features the workspace enables. `cargo tree -e features` shows which optional content is compiled in. `cargo tree -i <crate> --target all` shows whether a crate in the lock file is built at all.
- **Licence texts.** They were read in each crate's folder in the local cargo registry (`<cargo registry>` below), and for the Rust toolchain under `<sysroot>/share/doc/`. Font name tables were read from the TTF files.
- **Vendors' terms.** Microsoft's licence documents were downloaded from the pages the links resolve to: the .docx files on visualstudio.microsoft.com and the Windows SDK `sdk_license.rtf`. Their redistribution lists were read on learn.microsoft.com. The other projects' licence files and terms pages are named in each row.
- **Build trial.** The development PC built the workspace for x86_64-pc-windows-gnu in a separate target folder, as an alternative to Microsoft's libraries. The resulting program was run.
- **Method.** Three researchers collected the facts. A checker re-opened every source whose licence is not plainly on the list, and every Microsoft, font and NSIS source, then corrected the findings. What could not be opened is listed under [Unverified](#unverified).

## Result in one table

| Group | Count | Licences | Verdict |
|---|---:|---|---|
| Workspace crates | 12 | MIT OR Apache-2.0 | free |
| Third-party crates whose expression can be met from the list | 420 of 429 | MIT, Apache-2.0, BSD-2/3-Clause, ISC, Zlib, alone or as one choice of an OR (Unlicense, 0BSD, LGPL-2.1, GPL-2.0 and Apache-2.0 WITH LLVM-exception appear only as the other choice; `dpi` is Apache-2.0 AND MIT, both on the list) | free (MIT and Apache notices go with the program) |
| Crates that need Unicode-3.0 | 6 (yoke, zerofrom, yoke-derive, zerofrom-derive; unicode-ident and unicode-properties as AND) | Unicode-3.0 | free with conditions (notice); the exception names "Unicode data", but yoke and zerofrom are code, so the owner should confirm |
| The UI library's fonts (`epaint_default_fonts` 0.38.0) | 1 crate, 3 fonts compiled in | Ubuntu Font Licence 1.0; MIT plus the Bitstream Vera Licence (Hack); MIT (egui-icons). The recorded OFL-1.1 font is **not** compiled in | free with conditions. The recorded exception names the wrong set, so it needs a decision |
| Crates in the lock file that are never built | 2 (clipboard-win, error-code) | BSL-1.0 | not in any build today |
| Content under another licence inside an MIT crate, Linux only | 1 (wayland-protocols-plasma: blur.xml) | LGPL-2.1-or-later on the protocol file the bindings are generated from | needs a decision |
| Rust standard library, linked into every program | - | Apache-2.0 OR MIT; `library/core/src/unicode` Unicode-3.0; compiler-builtins Apache-2.0 WITH LLVM-exception AND (Apache-2.0 OR MIT) | free with conditions (Unicode notice) |
| Windows build chain (MSVC CRT and Windows SDK libraries, statically linked) | 3 libraries | Visual Studio and Windows SDK licence terms | **needs a decision** |
| Build and CI tools in use | about 12 | MIT / Apache / GPL tools that are only run; Swatinem/rust-cache is LGPL-3.0 | free; rust-cache is outside the list (CI only) |
| Planned additions | about 15 | mostly MIT / Apache; NSIS LZMA module CPL-1.0 with a linking exception; AppImage runtime LGPL-2 (libfuse); managed Python bundles Sleepycat, FTL, TCL and others | free with conditions or **needs a decision**, per row below |

Linked into the shipped program, by the counts above (third-party crates, normal edges, proc-macros excluded): Windows 145, Linux 207, macOS 147.

## Every licence outside the project's list

**Unicode License V3 (Unicode-3.0)**
- What uses it:
  - `yoke` 0.8.4 and `zerofrom` 0.1.8, linked on all three systems through harfrust, read-fonts and skrifa, which epaint uses. Their proc-macros `yoke-derive` and `zerofrom-derive` run at build time.
  - The Unicode part of `unicode-ident` 1.0.27 (linked through chumsky and naga) and of `unicode-properties` 0.1.5 (linked through epaint).
  - The Rust standard library's `library/core/src/unicode` ("License: Unicode-3.0", `<sysroot>/share/doc/rust/COPYRIGHT-library.html`), which is in every Rust program.
  - `unicode-general-category` 1.1.0 is declared Apache-2.0, but its tables are generated from the Unicode Character Database 16.0.0 (header of `src/tables.rs`). The Unicode notice that has to be shipped anyway covers that data.
- Role: linked code and data.
- Quote (`<cargo registry>/yoke-0.8.4/LICENSE`; `zerofrom-0.1.8/LICENSE` and `unicode-ident-1.0.27/LICENSE-UNICODE` are identical): "Permission is hereby granted, free of charge, to any person obtaining a copy of data files ... or software ... to deal in the Data Files or Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, and/or sell copies of the Data Files or Software ... provided that either (a) this copyright and permission notice appear with all copies of the Data Files or Software, or (b) this copyright and permission notice appear in associated Documentation."
- Conditions:
  - The notice goes with the program or into its documentation.
  - The copyright holder's name may not be used to promote it.
  - No fee and no field-of-use limit.

**Ubuntu Font Licence 1.0 (Ubuntu-Light.ttf)**
- What uses it: `epaint_default_fonts` 0.38.0. epaint's `font_definitions.rs` uses `UBUNTU_LIGHT` on every system as the proportional UI font.
- Role: a font compiled into the program.
- Quote (`<cargo registry>/epaint_default_fonts-0.38.0/fonts/UFL.txt`): "Permission is hereby granted, free of charge, to any person obtaining a copy of the Font Software, to propagate the Font Software, subject to the below conditions: 1) Each copy of the Font Software must contain the above copyright notice and this licence." The definition of propagating includes distribution "with or without charging a redistribution fee". "This licence does not grant any rights under trademark law and all such rights are reserved."
- Conditions:
  - The copyright line and the licence go with every copy.
  - The crate's UFL.txt has no copyright line. It is only in the font's name table: "Copyright 2011 Canonical Ltd." (read from the TTF this session). The notices file must therefore add that line.
  - Modified versions must be renamed.
  - The font stays under this licence.
  - The name table also says Ubuntu and Canonical are registered trademarks.

**Bitstream Vera Licence plus MIT (Hack-Regular.ttf), not declared by the crate**
- What uses it: `epaint_default_fonts` 0.38.0, as the monospace font (`HACK_REGULAR`) used by the code editor, on every system.
  - The crate declares `(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0`, and that expression leaves this licence out.
  - A tool that reads only the licence field (a notices generator, cargo-deny) will miss it.
- Role: a font compiled into the program.
- Quote (`fonts/Hack-Regular.txt`; the same text is in the TTF name table):
  - "The above copyright and trademark notices and this permission notice shall be included in all copies of one or more of the Font Software typefaces."
  - "The Font Software may be sold as part of a larger software package but no copy of one or more of the Font Software typefaces may be sold by itself."
- Conditions:
  - The Hack MIT notice (Source Foundry Authors) and the Bitstream Vera notice go with the program.
  - The font may not be sold on its own.
  - A modified font may not use the names "Bitstream" or "Vera".

**MIT (egui-icons.ttf), with third-party logos**
- What uses it: `epaint_default_fonts` 0.38.0 compiles in `EGUI_ICONS` unconditionally.
- `fonts/egui-icons.txt` describes the glyphs: "U+E618 the Android logo, U+E61F the Windows logo, U+E624 the GitHub logo, U+E625 the word `git`, U+F8FF the Apple logo". It also says "The license is that of emoji-icon-font.ttf". That file, `emoji-icon-font-mit-license.txt`, is the MIT licence of John Slegers, 2014.
- OpenStation's own code never draws these glyphs: there is no `special_emojis` and no such code point under `crates/`.
- Conditions:
  - The MIT notice goes with the program.
  - The logos are trademarks, and no copyright licence covers that. This is a human note, not a cost.

**SIL Open Font License 1.1 (NotoEmoji-Regular.ttf): recorded, but not in the program**
- The font is compiled in only with the crate feature `monochrome_emoji_fonts` (`epaint` `font_definitions.rs`: `#[cfg(feature = "monochrome_emoji_fonts")]`).
- `cargo tree -e features --target all` shows only `epaint_default_fonts feature "default"` enabled, and no "monochrome" anywhere. OpenStation enables eframe `default_fonts`, which does not turn the feature on.
- Quote (`fonts/OFL.txt`):
  - "Permission is hereby granted, free of charge, to any person obtaining a copy of the Font Software, to use, study, copy, merge, embed, modify, redistribute, and sell modified and unmodified copies of the Font Software, subject to the following conditions:"
  - "Neither the Font Software nor any of its individual components, in Original or Modified Versions, may be sold by itself."
- The OFL-1.1 entry is still needed in the policy file: the crate's AND expression names it, so a licence-field check cannot pass without it.

**LGPL-2.1-or-later inside an MIT crate: wayland-protocols-plasma 0.3.12 (Linux only)**
- What uses it: openstation-app enables the eframe features `"wayland", "x11"`. winit 0.30.13 then links `wayland_protocols_plasma::blur::client::org_kde_kwin_blur` (`winit/src/platform_impl/linux/wayland/types/kwin_blur.rs`).
- The crate generates these Rust bindings at compile time from `plasma-wayland-protocols/src/protocols/blur.xml`.
- Not on Windows or macOS.
- Quote: the crate's `Cargo.toml` says `license = "MIT"`. `blur.xml` says "SPDX-License-Identifier: LGPL-2.1-or-later". Of the 30 protocol files in the crate, 17 carry that identifier, 10 MIT-CMU, 1 BSD-3-Clause and 1 MIT, and 1 carries none.
- Conditions: whether the LGPL reaches bindings generated from an interface description is not answered by any text read here. LGPL is not a fee, but it is copyleft and outside the owner's list. A human decides (see the questions).

**Licences that appear only as the other choice of an OR, where the list's side is taken**
- `self_cell` 1.3.0 (linked everywhere, through epaint): "Apache-2.0 OR GPL-2.0-only" (`Cargo.toml`). `LICENSE-APACHE` is in the crate. Take Apache-2.0.
- `memchr`, `byteorder`, `byteorder-lite` (linked) and `same-file`, `walkdir`, `winapi-util` (dev): "Unlicense OR MIT". Take MIT. The Unlicense text itself (`memchr-2.8.3/UNLICENSE`) also allows "any purpose, commercial or non-commercial, and by any means."
- `adler2` 2.0.1: "0BSD OR MIT OR Apache-2.0". Take MIT.
- `rustix`, `linux-raw-sys` (Linux): "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT". Take Apache-2.0 or MIT.
- `r-efi` 5.3.0 / 6.0.0: "MIT OR Apache-2.0 OR LGPL-2.1-or-later". `cargo tree -i r-efi@6.0.0` finds it only with `--target all` (getrandom on UEFI). It is in none of the three builds.

**BSL-1.0, in the lock file only: clipboard-win 5.4.3, error-code 3.4.0**
- They come through arboard, behind egui-winit's optional clipboard feature, which ADR-012 refused. `cargo tree -i clipboard-win --target all -e all` prints nothing.
- If they were ever built, `error-code-3.4.0/LICENSE` waives the notice for "machine-executable object code generated by a source language processor."

**Other content compiled in without a licence of its own**
- `eframe` 0.38.0 compiles in its `data/icon.png` (the egui logo) as the default window icon: `src/native/epi_integration.rs:515`, `include_bytes!("../../data/icon.png")`. OpenStation sets no window icon of its own yet; there is no `with_icon` under `crates/`.
- The image is under eframe's MIT OR Apache-2.0.
- REL-b1a's own icon replaces it.

## The Windows build chain

**What is linked**
- The Windows program is built for x86_64-pc-windows-msvc with rust-lld.
- `.cargo/config.toml` sets `+crt-static`, so the program statically links three Microsoft libraries:
  - `libcmt.lib` and `libvcruntime.lib`, from MSVC;
  - `libucrt.lib`, from the Windows SDK.
- Microsoft's table names exactly these three as the statically linked CRT (https://learn.microsoft.com/en-us/cpp/c-runtime-library/crt-library-features).
- The optimized program of 2026-12-23 (25.4 MB) contains no reference to VCRUNTIME140, ucrtbase.dll or api-ms-win-crt (checked this session).

**Where the libraries come from**
- The launcher (`scripts/openstation.ps1`) downloads them with xwin 0.10.0 after the user accepts `https://go.microsoft.com/fwlink/?LinkId=2086102`. The other route is Visual Studio Build Tools through winget.
- xwin's source hard-codes that link: "Do you accept the license at https://go.microsoft.com/fwlink/?LinkId=2086102 (yes | no)?". Its own comment says the link "should probably" be read "from the manifest in the future".
- The link answers 302 to `visualstudio.microsoft.com/license-terms/mlt031519/`. That page holds the Visual Studio **2019** Build Tools terms (EULAID VS_2019_DiagnosticBuildTools_ENU.1033).
- xwin's defaults are `manifest_version` "17" and channel "release", which is Visual Studio **2022**. So the text the user accepts is not the text of the release the files come from.

**What the Microsoft terms say (documents opened this session)**
- **Visual Studio 2022 Build Tools terms** (EULAID VS_2022_Tools_2024Mar_ENU.1033, linked from https://visualstudio.microsoft.com/license-terms/vs2022-ga-diagnosticbuildtools/):
  - "This software is licensed as a supplement to Visual Studio Community, Visual Studio Professional, and Visual Studio Enterprise (collectively, "Visual Studio Products"). Use of the software requires a valid license to one of the Visual Studio Products."
  - The one way to use them without such a licence covers "C++ components that (i) have been released by a third party under an open-source software license approved by the Open Source Initiative". OpenStation's own program is not a third-party component.
  - Scope: you may not "provide the software as a stand-alone offering or combine it with any of your applications for others to use".
  - The document has no Distributable Code section. The word "Distributable" does not occur in it.
- **Visual Studio 2019 Build Tools terms** (the page the launcher shows): "You may install and use any number of copies of the software to use solely with Visual Studio Community, Visual Studio Professional, and Visual Studio Enterprise, to develop and test your applications." The same "combine it with any of your applications for others to use" restriction applies, and there is no Distributable Code section.
- **Visual Studio Community 2022 terms** (https://visualstudio.microsoft.com/license-terms/vs2022-ga-community/, .docx):
  - "If you are an individual working on your own applications, either to sell or for any other purpose, you may use the software to develop and test those applications."
  - For organisations: "Any number of your users may use the software to develop and test applications released under Open Source Initiative (OSI) approved open source software licenses."
  - Otherwise "up to 5 of your individual users" if not an enterprise, where an enterprise has "more than 250 PCs or users or (b) one million U.S. dollars" in annual revenue. An enterprise may use it for "(i) open source" only.
  - Redistribution: "You may copy and distribute the object code form of code listed on the Distributable List located at https://aka.ms/vs/17/redistribution", provided you "add significant primary functionality to it in your applications; and require distributors and external end users to agree to terms that protect the Distributable Code at least as much as this agreement."
- **The Visual Studio 2022 Distributable List** (https://learn.microsoft.com/en-us/visualstudio/releases/2022/redistribution):
  - Under "Visual C++ Runtime Files" it names the merge modules and "any of the files within the following folder and its subfolders ... [VisualStudioFolder]\VC\redist".
  - It does **not** name `libcmt.lib` or `libvcruntime.lib`.
  - It adds: "Distribution of the Visual C++ Runtime Redistributable package, merge modules, and individual binaries obtained from those pages is limited to licensed Visual Studio users".
  - Microsoft's CRT page marks only the debug static libraries "Not redistributable". That page is documentation, not licence terms.
- **Windows SDK terms** (https://aka.ms/WinSDKLicenseURL, redirecting to `sdk_license.rtf`, "MICROSOFT WINDOWS SOFTWARE DEVELOPMENT KIT (SDK) FOR WINDOWS 10"):
  - Use needs no Visual Studio licence: "You may install and use any number of copies of the software on your devices to design, develop and test your programs that run on a Microsoft operating system."
  - Distribution: "For any Distributable Code having a filename extension of .lib, distribute only the results of running such Distributable Code through a linker with your program". Further conditions: "Require distributors and external end users to agree to terms that protect it at least as much as this agreement"; "Display your valid copyright notice on your programs"; "Indemnify, defend, and hold harmless Microsoft from any claims, including attorneys fees, related to the distribution or use of your programs"; and Distributable Code may not run "on a platform other than the Microsoft operating system platform".
  - The SDK redistribution list (https://learn.microsoft.com/en-us/legal/windows-sdk/redist, "UPDATED 10/21/2024"): "the .lib files under the following directories may be distributed unmodified when built as part of your program", including `Lib\<version>\um\x64` and `Lib\<version>\ucrt\x64`.

**What this means, read from the texts only**
- **Using the build tools is free** only for someone who holds a Visual Studio Community licence (or a paid one) and fits one of its cases:
  - an individual on their own applications;
  - an organisation building an OSI-licensed application (OpenStation is MIT OR Apache-2.0 today);
  - a non-enterprise organisation with up to 5 users.
- **A cost appears in one case:** an enterprise building a version of OpenStation that is not OSI-licensed would need Professional or Enterprise, which are paid.
- **Shipping the statically linked MSVC CRT is not settled by the texts.**
  - The Build Tools terms forbid combining the software with applications "for others to use".
  - The Community Distributable List names the redist folder, not the static libraries.
- **The SDK part is allowed with conditions that today's release does not meet:**
  - no end-user terms that protect Microsoft's code;
  - no copyright notice shown by the program;
  - the indemnity is an obligation the owner takes on.
- **Dropping `+crt-static` does not remove statically linked Microsoft code.**
  - Microsoft's CRT page says of the CRT start-up library: "This library is always statically linked, even when using a dynamically linked UCRT". With `/MD` that library is `msvcrt.lib`, which is also not on the Distributable List.
  - The program would also need the VC++ Redistributable on every PC. That is the opposite of the decision of 2026-12-15 that the Windows program needs no VC++ runtime.

**What a company should decide**
1. Does the publisher hold, or accept, a Visual Studio Community licence? Does it rely on the individual case or on the OSI case?
2. Will OpenStation always be released under an OSI licence? If it may become proprietary at an enterprise, the msvc route costs money.
3. Is shipping the static CRT acceptable on the reading above, or does it want a lawyer's reading, or a route without Microsoft libraries?
4. Does it accept the SDK conditions: end-user terms, a copyright notice in the program, and the indemnity?

**The alternatives, and what was tried on the development PC**
- **x86_64-pc-windows-gnu (MinGW-w64).** No Microsoft terms apply. The program imports `msvcrt.dll`, which is part of Windows.
  - What it links statically:
    - the MinGW-w64 runtime (ZPL-2.1 and BSD-style notices);
    - libgcc, under the GCC Runtime Library Exception: "You have permission to propagate a work of Target Code formed by combining the Runtime Library with Independent Modules ... You may then convey such a combination under terms of your choice" (`<sysroot>/share/doc/COPYING.RUNTIME`);
    - winpthreads (MIT plus BSD-3; binary redistributions must reproduce the notice "in the documentation and/or other materials").
  - The MinGW-w64 runtime notice (https://raw.githubusercontent.com/mingw-w64/mingw-w64/master/COPYING.MinGW-w64-runtime/COPYING.MinGW-w64-runtime.txt) lists "FIXME: Cephes math lib / Copyright (C) 1984-1998 Stephen L. Moshier" with no explicit licence.
  - Tried:
    - The workspace builds once a `dlltool` is on PATH: the project's llvm-ar copy.
    - The `kine` and `rapid-core` tests pass.
    - The app **crashes before `main`**. This session it was re-run with `--version`: exit code 0xC0000005, the same as ADR-005. The cause is not known.
- **x86_64-pc-windows-gnullvm.** No Microsoft terms apply. It uses the UCRT that ships with Windows 10 and 11, the MinGW-w64 runtime and LLVM libunwind (Apache-2.0 WITH LLVM-exception). **Not tried:** the target is not installed, and adding it is a toolchain change that needs the owner's OK. Whether it shares the gnu crash is unknown.
- **msvc built only in CI** on GitHub's `windows-latest` (Visual Studio Enterprise 2022 preinstalled). Whether the runner's licence covers the owner's builds was not found in any text read here. The redistribution questions stay the same.

**Recommendation.** Stay on msvc for now, on the basis of Visual Studio Community's OSI case, while OpenStation stays MIT OR Apache-2.0. Record that basis and its limit in an ADR. Make the launcher show the terms that actually apply, and meet the SDK conditions in the release (LIC-2). Keep a route without Microsoft libraries open as a time-boxed experiment (LIC-3), for the day the licence basis changes. The owner decides first (questions 3 and 4).

## Tools and planned additions

| Item | Role | Licence (source) | Verdict |
|---|---|---|---|
| rustc, cargo, clippy, rustfmt 1.100.1 | build tools | "Except as otherwise noted ... Rust is licensed under the Apache License, Version 2.0 or the MIT license, at your option." (`<sysroot>/share/doc/rust/COPYRIGHT.html`) | free |
| Rust standard library, x86_64-pc-windows-msvc | linked | Its rlibs are std, core, alloc, compiler_builtins, unwind, std_detect, cfg_if, hashbrown, rustc_demangle, windows_link (plus test-only getopts). All are MIT OR Apache-2.0, except `core/src/unicode` (Unicode-3.0) and compiler-builtins (Apache-2.0 WITH LLVM-exception AND (Apache-2.0 OR MIT)). The LLVM exception waives Apache 4(a), 4(b), 4(d) "if, as a result of your compiling your source code, portions of this Software are embedded into an Object form" (`licenses/LLVM-exception.txt`) | free with conditions (Unicode notice) |
| rust-lld | linker | "src/llvm-project License: Apache-2.0 WITH LLVM-exception AND NCSA" (COPYRIGHT.html); a linker puts none of its own code into the output | free |
| rust-mingw (host toolchain is windows-gnu) | builds the host's build scripts and proc-macros only | GPL with the GCC Runtime Library Exception (`<sysroot>/share/doc/README.txt`, `COPYING.RUNTIME`); not in the msvc program | free |
| xwin 0.10.0, rustup | build tools, fetched | Apache-2.0 OR MIT (their Cargo.toml, per the researcher's fetch) | free; the Microsoft files xwin fetches are covered above |
| Git, winget, tar.exe, curl | run, not shipped | GPL-2.0 ("The act of running the Program is not restricted"), MIT, part of Windows, curl licence (per the researcher's fetches) | free |
| GitHub Actions, public repository | CI | "The use of standard GitHub-hosted runners is free:" ... "In public repositories"; "Larger runners are billed for public repositories." (https://docs.github.com/en/billing/concepts/product-billing/github-actions) | free on standard runners |
| actions/checkout, dtolnay/rust-toolchain | CI | MIT (researcher's fetch) | free |
| Swatinem/rust-cache@v2 (in `ci.yml`) | CI | "GNU LESSER GENERAL PUBLIC LICENSE Version 3" (its LICENSE). Running it costs nothing, but it is outside the list. actions/cache is MIT ("The MIT License (MIT) / Copyright (c) 2018 GitHub, Inc. and contributors") | needs a decision: replace or record |
| libfuzzer-sys 0.4.13 (approved, CI only) | CI fuzzing | Cargo.toml: `license = "(MIT OR Apache-2.0) AND NCSA"`. The repository root holds `LICENSE-MIT` and `LICENSE-APACHE`. The vendored libFuzzer sources carry "SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception" (`libfuzzer/FuzzerDriver.cpp`), not an NCSA header. Never shipped | free; the exception stands |
| cargo-fuzz 0.13.2 | CI | MIT OR Apache-2.0 (researcher's fetch) | free |
| NSIS 3.13 (REL-b1b) | its stub and modules end up inside the installer | "Permission is granted to anyone to use this software for any purpose, including commercial applications" (zlib/libpng). This holds "with the exception of the compression modules". The LZMA module is under the Common Public License 1.0 with an exception: its authors "expressly permit you to statically or dynamically link your code (or bind by name) ... without subjecting your linked code to the terms of the Common Public license version 1.0" (https://nsis.sourceforge.io/License). REL-b1b plans `SetCompressor /SOLID lzma` | free with zlib or bzip2 compression; LZMA brings CPL-1.0 code into the installer and needs a decision |
| AppImage type-2 runtime (REL-b2) | inside every AppImage | MIT, plus statically linked musl, **libfuse "licensed under the terms of" LGPL2**, squashfuse, libzstd, zlib (https://raw.githubusercontent.com/AppImage/type2-runtime/main/LICENSE) | needs a decision |
| python-build-standalone CPython, installed by uv (M8-4a*) | downloaded to the user's PC; shipped only by `pack --with-python` (m8-s4-ext, off by default) | "Most licenses are fairly permissive." "Notable exceptions to this are GDBM and readline, which are both licensed under GPL Version 3." "We build CPython against libedit" (https://gregoryszorc.com/docs/python-build-standalone/main/running.html). Berkeley DB: "Versions 6.0.19 and older are licensed under the more permissive Sleepycat License"; "On Linux, we build the `_dbm` extension against Berkeley DB 6.0.19"; "Users can remove the extension if they wish to avoid the Berkeley DB license" (https://docs.astral.sh/python-build-standalone/technotes/). The Sleepycat licence says redistributions "must be accompanied by information on how to obtain complete source code for the DB software", and per its condition 3 this extends to software that uses it (https://opensource.org/license/sleepycat) | free while uv downloads it on the user's PC; `--with-python` needs a decision |
| uv, ruff, GitHub CLI, appimagetool | planned tools | MIT or Apache-2.0 (researchers' fetches) | free |
| debugpy (extension authors install it; OpenStation ships none) | planned, not shipped | MIT, vendoring pydevd under EPL-1.0 (researcher's fetch) | free for OpenStation; the extension docs should say who ships it |
| macOS SDK / Xcode, hdiutil, codesign, security; dpkg-deb, lintian, xvfb; secret-tool | planned system tools | not opened | unverified |
| Paid AI providers | the user's own accounts | "Customer is responsible for fees incurred by its account" (Anthropic commercial terms, researcher's fetch) | costs the user, not OpenStation, unless OpenStation ships a key |

## Obligations a release must carry

These go into `THIRD-PARTY-NOTICES.txt` from REL-b1b, beside the program in the installer, the transfer archive, the dmg and the deb.
- The MIT and Apache-2.0 notices of every linked crate.
  - 14 linked crates on Windows ship no licence file in their crate folder: accesskit, accesskit_consumer, accesskit_windows, accesskit_winit, ecolor, eframe, egui, egui-wgpu, egui-winit, emath, epaint, epaint_default_fonts (code part), profiling, spirv.
  - The researcher counted 15 such crates on Linux and 30 on macOS, the objc2 family among them.
  - Their texts must be taken from the upstream repositories and kept in the repository (proposal: `packaging/licences/<crate>/`).
- The Unicode License V3 text, for the Rust standard library, yoke, zerofrom, unicode-ident, unicode-properties and the UCD-derived tables.
- The Ubuntu Font Licence 1.0, with the line "Copyright 2011 Canonical Ltd.".
- The Hack notice: the MIT licence of Source Foundry Authors and the Bitstream Vera Licence (the whole `Hack-Regular.txt`).
- The emoji-icon-font MIT licence (John Slegers, 2014).
- If `monochrome_emoji_fonts` is ever turned on: the OFL-1.1 with Noto Emoji's copyright line.
- Vendored notices inside on-list crates, for example `tracing-core` `src/spin/LICENSE`, `dpi` `LICENSE-LIBM-MIT`, and `LICENSE-THIRD-PARTY` in atomic-waker, futures-lite and parking on Linux. REL-b1b's script already collects every `LICENSE*`/`COPYING*`/`NOTICE*` file in a crate folder.
- Windows, if the msvc route stays (LIC-2):
  - a "Microsoft runtime components" section naming libcmt, libvcruntime and libucrt;
  - end-user terms that protect them, worded as the owner decides;
  - a copyright notice that the program itself displays.
- Linux, if the Wayland binding is kept: a line naming wayland-protocols-plasma's blur protocol and its LGPL-2.1-or-later marking, and whatever the owner's decision requires.
- Changes to other briefs, made at integration:
  - REL-b1b, the notices script:
    - read the allowed list and the exceptions from LIC-1's policy file, not from a second `packaging/licence-exceptions.txt`;
    - add the content rows that the licence fields miss (Hack/Bitstream Vera, the Canonical copyright line);
    - take the texts of crates without licence files from `packaging/licences/`, instead of failing;
    - use `SetCompressor /SOLID zlib` unless the owner accepts LZMA.
  - REL-b2: no AppImage unless the owner accepts its runtime.
  - M8-4a4: `pack --with-python` copies the runtime's licence texts, and on Linux leaves out `_dbm` and Berkeley DB, or is not offered on Linux, unless the owner approves Sleepycat.
  - `ci.yml`: replace Swatinem/rust-cache with actions/cache, or record it as a CI-only exception.

## Work packages

### LIC-1 - The licence rule as a test (app, M)

Files:
- `packaging/licence-policy.txt` (new). The one list, read by this test and by REL-b1b's notices script.
- `crates/openstation-app/tests/licence_rule.rs` (new). The app crate already depends on `serde_json`, so no new crate is needed.
- `docs/plan/notes/LIC-1.md`.

Steps:
1. Write `packaging/licence-policy.txt`. It is a line format; `#` starts a comment.
   - `allow <SPDX id>`, one row for each of MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib.
   - `except <SPDX id> | crates=<name,name> | scope=<linked|build|dev|ci> | source=<licence file or URL> | decision=<docs/decisions.md entry>`.
   - `content <crate>@<version> | <file in the crate> | <licence> | sha256=<hex> | source=... | decision=...`, for licences a crate carries but does not declare.
   - Initial rows, each written only once the owner's answer exists (see the questions):
     - `except Unicode-3.0` for yoke, yoke-derive, zerofrom, zerofrom-derive, unicode-ident, unicode-properties;
     - `except Ubuntu-font-1.0` and `except OFL-1.1` for epaint_default_fonts;
     - `except NCSA` for libfuzzer-sys, scope ci;
     - `content epaint_default_fonts@0.38.0 | fonts/Hack-Regular.txt | Bitstream-Vera AND MIT`;
     - `content wayland-protocols-plasma@0.3.12 | plasma-wayland-protocols/src/protocols/blur.xml | LGPL-2.1-or-later`, only if the owner accepts it; otherwise LIC-4 removes the crate.
2. In the test:
   - Run `cargo metadata --format-version 1 --locked --filter-platform <triple>`, offline when `CARGO_NET_OFFLINE` is set. Use the `CARGO` environment variable for the cargo path, with the workspace root as working folder. Do it for each of the three triples.
   - Walk `resolve` from the workspace members along normal, build and dev edges. The rule covers the tools and libraries the build needs, so build-time crates count too.
   - Parse each package's `license` with a small SPDX parser written in the test: OR, AND, WITH, parentheses, and the old `/` read as OR.
   - Pass an expression when it can be satisfied from the `allow` rows plus the `except` rows that name that crate. `X WITH LLVM-exception` passes when X is allowed.
   - A package without a `license` field fails, unless an `except` row names it with `license-file` and a source.
3. For each `content` row: find the crate's folder from `manifest_path`, require the version to match, and compare the file's SHA-256. Any change forces a person to read the file again.
4. Fail when an `except` or `content` row no longer matches any package in any of the three graphs, so the list cannot rot.
5. Error messages name the crate, the version, the expression, the path that brings it in (its first parent in the graph) and the file to edit.
6. When the fuzz workspaces of M1-a3 exist, their `Cargo.toml` files run through the same check with scope `ci`. Until then the test notes that none exist.

Tests (in `licence_rule.rs`):
- `every_crate_meets_the_licence_rule_on_windows_linux_and_macos`.
- `the_spdx_reader_reads_the_forms_in_the_lock_file`: `MIT/Apache-2.0`, `(MIT OR Apache-2.0) AND Unicode-3.0`, `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT`, `Apache-2.0 OR GPL-2.0-only`.
- `a_copyleft_only_crate_fails`: a metadata fixture with a `GPL-3.0-only` package and one with `BSL-1.0` must both fail, with the crate's name in the message. This proves the test can fail.
- `content_pins_match_the_files`.
- `every_exception_is_still_used`.
- `the_lock_only_crates_stay_out`: clipboard-win and error-code are not in any of the three graphs. If a feature change brings them in, the test asks for a BSL-1.0 decision.

CI: an ordinary test, so it runs in `ci.yml` on Windows, Linux and macOS. Each runner checks all three triples, because `--filter-platform` does not need the target installed.

### LIC-2 - The Windows build chain on record (app, M)

Only after the owner has answered questions 3 and 4. Steps for the recommended option, msvc on the Community OSI basis:
1. Notes for `docs/decisions.md`: an ADR "Windows build chain and Microsoft terms". It quotes the four texts above, the basis chosen, its limit (a non-OSI release at an enterprise needs a paid licence), the open static-CRT reading as the owner decided it, and the SDK conditions accepted.
2. `scripts/openstation.ps1`:
   - Replace the single `$MsLicenseUrl` with the three texts that apply, each as a line: the VS 2022 Build Tools terms page, the VS Community 2022 terms page and https://aka.ms/WinSDKLicenseURL. Add a line saying that the Build Tools require a Visual Studio licence.
   - Keep `accept` and `--accept-microsoft-license`.
   - Add a `doctor` row "Microsoft terms: accepted on <date> (Build Tools 2022, Community 2022, Windows SDK)".
   - Keep `openstation.sh` in step where the text is shown.
3. The program displays its copyright notice, as the SDK terms require: `--version` prints "Copyright (c) The OpenStation Authors - MIT OR Apache-2.0", and Help > About shows the same line through `i18n.rs`.
4. A "Microsoft runtime components" section for REL-b1b's notices, with the end-user terms text the owner approves. Shown on the installer's licence page and kept in the transfer archive.

Tests:
- A launcher self-test (the ps1 already has self-tests) that checks the prompt names the three URLs and that `doctor` prints the row.
- `version_output_carries_the_copyright_line` in the app's CLI tests.
- At integration: `openstation.cmd smoke` and `doctor`.

The owner must decide first:
- whether they hold or accept a VS Community licence, and on which case;
- whether OpenStation stays OSI-licensed;
- the static-CRT reading;
- the SDK end-user terms and the indemnity.

If the owner chooses a route without Microsoft libraries instead, LIC-2 becomes "switch the default Windows target" after LIC-3 succeeds. The steps are in the researcher's list: `$Triple`, the kit routes, `.cargo/config.toml`, CI `--target`, the docs that name the triple, and pack.

### LIC-3 - A Windows build without Microsoft libraries (app, M, only if the owner asks)

A time-boxed experiment (one day).
1. With the owner's OK, run `rustup target add x86_64-pc-windows-gnullvm`. Build the workspace with rust-lld as the linker in a separate target folder, then run `--version` and `--smoke`.
2. If it starts, run the full test suite and compare start-up time and the per-frame budget with the msvc build. Every platform must stay smooth (D32).
3. If gnullvm also crashes before `main`, spend at most the rest of the day on the gnu crash. Compare the import tables of the gnu program with those of the msvc program (`llvm-objdump -p`), and try the GNU dlltool in place of the llvm-ar copy.
4. Write down what was found, with the quoted output, and which notices the route needs: MinGW-w64 runtime, LLVM libunwind, winpthreads for gnu, and the Cephes question.

Tests: the quoted output of the build, the test suite and the smoke run. No code change is committed unless the owner then chooses the switch.

### LIC-4 - Linux without the LGPL-marked binding (app, S, only if the owner chooses it)

In `crates/openstation-app/Cargo.toml`, enable eframe `wayland` only through a feature that Linux release builds leave off, or drop it. Linux then runs through X11 or XWayland.

Tests:
- `cargo tree --target x86_64-unknown-linux-gnu -i wayland-protocols-plasma` prints nothing. LIC-1's `content` row then fails as unused and is removed.
- The Linux CI smoke run passes.
- The cost to native Wayland (scaling, smoothness) is measured and recorded under D32.

## Questions for the owner

1. **Fonts.** The recorded exception names OFL-1.1, but the fonts actually compiled in are Ubuntu Light (Ubuntu Font Licence 1.0), Hack (MIT plus the Bitstream Vera Licence) and egui-icons (MIT, with the Android, Windows, GitHub and Apple logos). Accept exactly these, and keep OFL-1.1 only because the crate's expression names it? *Recommendation:* yes. All three allow commercial use and redistribution inside a program, with notices. Replacing them would need fonts under the list's licences, and none were checked for that here.
2. **Unicode-3.0.** It covers code (yoke, zerofrom) and the Rust standard library, not only Unicode data. Extend the exception to "Unicode-3.0, data and code"? *Recommendation:* yes. The text grants the same rights for "Software" as for "Data Files", and the standard library cannot be built without it.
3. **Windows build chain, the licence basis.** Keep building with Microsoft's CRT and SDK libraries on the basis of a Visual Studio Community licence: the individual case, or the organisation case for an OSI-licensed application, which holds while OpenStation stays MIT OR Apache-2.0? *Recommendation:* yes, recorded in an ADR (LIC-2), with the limit written down: a proprietary release by an enterprise would need a paid Visual Studio licence. Confirm whether the project will always stay OSI-licensed.
4. **Windows, shipping the static CRT and the SDK conditions.** The texts do not say that `libcmt.lib` and `libvcruntime.lib` may be shipped inside the program. The SDK terms allow `libucrt.lib` only with end-user terms, a copyright notice in the program and an indemnity. Accept this reading, get a lawyer's reading, or move off Microsoft libraries? *Recommendation:* accept the SDK conditions (LIC-2 adds the notice and the terms). Have the static-CRT point read by someone qualified before the first public release. Allow LIC-3 as the way out.
5. **Allow `rustup target add x86_64-pc-windows-gnullvm` for the LIC-3 experiment?** *Recommendation:* yes, in a separate target folder, one day at most.
6. **Linux Wayland.** winit links bindings generated from a KDE protocol file marked LGPL-2.1-or-later, in a crate declared MIT. Keep it with a recorded content exception, or build Linux for X11 only (LIC-4)? *Recommendation:* keep native Wayland, because smoothness on current Linux desktops matters (D32). Record it as a content exception, and ask the wayland-rs maintainers how they license generated code. If the owner wants no copyleft-marked input at all, choose LIC-4.
7. **Installers.** NSIS with LZMA brings CPL-1.0 code (with a linking exception) into the Windows installer, and the AppImage runtime brings LGPL-2 libfuse into every AppImage. *Recommendation:* NSIS with zlib compression, and on Linux ship deb and tar.gz without AppImage. Both stay inside the list at no cost beyond a larger installer.
8. **`pack --with-python`.** Carrying the managed Python means redistributing its bundled components: Sleepycat on Linux, with a source condition; FreeType's FTL credit; TCL; OpenSSL Apache-2.0; and others. *Recommendation:* keep it off by default as planned. Before it is offered, approve the bundled list, ship its licence texts, and leave Berkeley DB (`_dbm`) out on Linux.
9. **CI cache.** Swatinem/rust-cache is LGPL-3.0, used in CI only. *Recommendation:* replace it with actions/cache, which is MIT and verified, so no exception is needed.
10. **Trademarks.** The egui-icons logos and the default egui window icon are other parties' marks. *Recommendation:* REL-b1a's own window icon replaces the egui logo. Keep the logo glyphs, which OpenStation never draws, with a trademark line in the notices.

## Unverified

- Which Microsoft text governs the CRT files xwin downloads from the Visual Studio 2022 manifest: the 2019 page the prompt links, or the 2022 Build Tools terms.
- Whether statically linked release `libcmt`/`libvcruntime` code may be shipped. The licence texts do not say.
- The Windows 11 SDK terms. Only the Windows 10 SDK terms behind https://aka.ms/WinSDKLicenseURL were opened, and xwin fetches whatever SDK version the manifest offers.
- Whether the Visual Studio licence of GitHub's `windows-latest` runners covers the owner's builds.
- The cause of the gnu pre-main crash. The fault address lies in the import table, which is a hypothesis, not a finding.
- Whether gnullvm starts (not tried), and whether Cephes code from libmingwex is linked into a gnu program.
- Whether the LGPL marking of `blur.xml` reaches the generated bindings. This is a legal question the texts do not answer.
- The obligations that come with CPL-1.0 (NSIS LZMA) and LGPL-2 (AppImage runtime). Their full texts were not read; both are avoided by the recommendations.
- The Sleepycat text was read from the OSI page only in fragments. The contents of the Windows python-build-standalone archive were not opened.
- macOS SDK and Xcode terms, and the macOS and Linux system tools (hdiutil, codesign, security, dpkg-deb, lintian, xvfb, secret-tool), were not opened.
- Taken from the researchers' fetches and not re-opened: the on-list licences of rustup, xwin, uv, ruff, cargo-fuzz, GitHub CLI, appimagetool, actions/checkout, dtolnay/rust-toolchain, Git, winget, curl and debugpy/pydevd; the counts of 15 (Linux) and 30 (macOS) crates without licence files; and the OpenAI and Google terms (not opened by anyone).
- `r-efi` and `clipboard-win` ship no licence file. Their expressions come from cargo metadata only, and neither is built.
- Trademark questions (Ubuntu and Canonical, the logos in egui-icons, the egui logo, ABB's names) and ABB's terms for its manuals are outside the copyright licences read here.
- File formats (STEP, ACIS SAT, STL, OBJ): only glTF's royalty-free statement was seen by a researcher. ADR-010's SAT notes remain [UNVERIFIED].

## Since the audit (2026-12-23, round 4)

Found by the packages built since; the full records are in [../decisions.md](../decisions.md), "Round 4 of the completion plan".

- **The gnu pre-main crash is explained** (LIC-3): the import libraries an llvm-dlltool makes, linked by GNU ld, leave 39 imports without an import descriptor. With GNU dlltool, or with rust-lld as the linker, the gnu program starts. The line "The cause of the gnu pre-main crash ... is a hypothesis" above is settled by it.
- **gnullvm starts** (LIC-3): the whole workspace builds for `x86_64-pc-windows-gnullvm`, the app starts, the tests pass, and none of the 36 MinGW-w64 runtime objects linked into it comes from a Cephes file. It links the MinGW-w64 runtime, under ZPL-2.1, which is outside the list; the switch waits for the owner (completion-plan.md, "Still open for the user"). Whether Cephes code is linked into a gnu program is still open (its 57 math objects were not traced to their sources).
- **Correction** (LIC-1): `unicode-ident-1.0.27/LICENSE-UNICODE` is not byte-identical to yoke's and zerofrom's `LICENSE` (SHA-256 prefixes F7DB8105 and F367C1B8); each is headed "UNICODE LICENSE V3", as is unicode-properties' `LICENSE-UNICODE`.
- **The fuzz workspace's crates, CI only** (M1-a3): `crates/rapid-core/fuzz/Cargo.lock` adds, beyond the root lock, arbitrary 1.5.0, cc 1.15.0, find-msvc-tools 0.1.18, getrandom 0.4.4, jobserver 0.1.36, libc 0.2.192, memchr 2.8.4, r-efi 7.2.0 (MIT OR Apache-2.0 OR LGPL-2.1-or-later; permissive side, UEFI targets only), serde / serde_core / serde_derive 1.0.230 and unicode-segmentation 1.14.0; each is free for commercial use (MIT / Apache-2.0 / Unlicense OR MIT), and libfuzzer-sys 0.4.13 is the approved NCSA exception.
- **The rule is a test now** (LIC-1): `packaging/licence-policy.txt` and `crates/openstation-app/tests/licence_rule.rs`.
