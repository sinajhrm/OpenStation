//! What the malformed-input test (`tests/malformed.rs`) and the time-boxed
//! fuzzer (`examples/backup_fuzz.rs`) share: the backup readers as targets,
//! their seeds, their token dictionaries and the oracle (REL-a3a).
//!
//! Every seed is synthetic: invented names and values in the layout the
//! crate's own tests use (`irc5.rs`, `cfg.rs`), written with the crate's own
//! tar writer.

// Each user of this module uses part of it.
#![allow(dead_code)]

use std::path::Path;

use backup::cfg::{CfgFile, CfgInstance};
use backup::irc5::{BackInfo, Irc5Backup, decode_text};
use backup::osbackup;
use backup::safe_path::Limits;
use backup::tar::TarArchive;

/// One entry point under test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// `TarArchive::parse`.
    Tar,
    /// `Irc5Backup::from_tar_bytes`, then the reads and the index rewrite
    /// (`without_files`) the app does on an opened backup.
    Irc5,
    /// `CfgFile::parse` on the text `decode_text` gives (lenient).
    Cfg,
    /// `BackInfo::parse` on the text `decode_text` gives (lenient).
    Backinfo,
    /// `osbackup::open`, the station backup, which reads the archive with
    /// `TarArchive::parse_strict` first; then the reads of a verified
    /// backup.
    Osbackup,
}

/// The longest refusal a strict reader may give, in characters: a name
/// longer than 96 characters is shown by its start and its length.
pub const MAX_MESSAGE_CHARS: usize = 400;

impl Target {
    /// Every target, in tag order.
    pub const ALL: [Target; 5] = [
        Target::Tar,
        Target::Irc5,
        Target::Cfg,
        Target::Backinfo,
        Target::Osbackup,
    ];

    /// The name used on the command line and in file names.
    pub fn name(self) -> &'static str {
        match self {
            Target::Tar => "tar",
            Target::Irc5 => "irc5",
            Target::Cfg => "cfg",
            Target::Backinfo => "backinfo",
            Target::Osbackup => "osbackup",
        }
    }

    /// The target called `name`.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.name() == name)
    }

    /// The extension a saved input gets (and that `--replay` reads back).
    pub fn extension(self) -> &'static str {
        match self {
            Target::Tar => "tar",
            Target::Irc5 => "irc5.tar",
            Target::Cfg => "cfg",
            Target::Backinfo => "backinfo",
            Target::Osbackup => "osbackup",
        }
    }

    /// The target of a saved input, by its file name.
    pub fn from_file_name(name: &str) -> Option<Self> {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".osbackup") {
            Some(Target::Osbackup)
        } else if lower.ends_with(".irc5.tar") {
            Some(Target::Irc5)
        } else if lower.ends_with(".tar") {
            Some(Target::Tar)
        } else if lower.ends_with(".cfg") {
            Some(Target::Cfg)
        } else if lower.ends_with(".backinfo") {
            Some(Target::Backinfo)
        } else {
            None
        }
    }

    /// The tag byte of a pool request for this target.
    pub fn tag(self) -> u8 {
        match self {
            Target::Tar => 0,
            Target::Irc5 => 1,
            Target::Cfg => 2,
            Target::Backinfo => 3,
            Target::Osbackup => 4,
        }
    }

    /// The target of a pool request's tag.
    pub fn from_tag(tag: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.tag() == tag)
    }

    /// Valid inputs to start from, each with a short name.
    pub fn seeds(self) -> Vec<(&'static str, Vec<u8>)> {
        match self {
            Target::Tar | Target::Irc5 => vec![
                ("backup-v7", backup_tar(false)),
                ("backup-ustar-wrapped", backup_tar(true)),
            ],
            Target::Cfg => vec![("eio", cfg_text().into_bytes())],
            Target::Backinfo => vec![("index", INDEX.as_bytes().to_vec())],
            Target::Osbackup => vec![("station", station_backup())],
        }
    }

    /// Tokens of the format, for fuzzkit's `InsertToken` mutation.
    pub fn dictionary(self) -> &'static [&'static str] {
        match self {
            Target::Tar | Target::Irc5 => TAR_TOKENS,
            Target::Cfg => CFG_TOKENS,
            Target::Backinfo => BACKINFO_TOKENS,
            Target::Osbackup => OSBACKUP_TOKENS,
        }
    }

    /// Run the entry point on `input` and judge its answer: `Ok` when the
    /// input was read, or refused with a message that names the format and
    /// the entry at fault; `Err` with a description otherwise. A panic is
    /// the caller's to catch.
    pub fn run(self, input: &[u8]) -> Result<(), String> {
        match self {
            Target::Tar => match TarArchive::parse(input.to_vec()) {
                Ok(archive) => {
                    for entry in archive.entries() {
                        let _ = archive.data(entry);
                    }
                    Ok(())
                }
                Err(e) => check_message(self, &e.to_string()),
            },
            Target::Irc5 => match Irc5Backup::from_tar_bytes(input.to_vec(), Path::new("fuzz.tar"))
            {
                Ok(backup) => exercise(&backup),
                Err(e) => check_message(self, &e.to_string()),
            },
            Target::Cfg => {
                let _ = CfgFile::parse(&decode_text(input).0);
                Ok(())
            }
            Target::Backinfo => {
                let _ = BackInfo::parse(&decode_text(input).0);
                Ok(())
            }
            Target::Osbackup => match osbackup::open(input.to_vec(), &Limits::DEFAULT) {
                Ok(verified) => {
                    let _ = verified.header().station.len();
                    let bytes: usize = verified.files().values().map(Vec::len).sum();
                    let _ = (bytes, verified.dirs().len());
                    Ok(())
                }
                Err(e) => check_message(self, &e.to_string()),
            },
        }
    }
}

/// A refusal of `TarArchive::parse_strict` names the format, the entry
/// and the byte offset, in a sentence of at most [`MAX_MESSAGE_CHARS`].
pub fn check_strict_message(message: &str) -> Result<(), String> {
    let lower = message.to_ascii_lowercase();
    if !(lower.contains("tar") && lower.contains("entry") && lower.contains("byte")) {
        return Err(format!(
            "a strict tar error that does not name the format, the entry and the byte: \
             {message:?}"
        ));
    }
    if message.chars().count() > MAX_MESSAGE_CHARS {
        return Err(format!(
            "a strict tar error of {} characters: {message:?}",
            message.chars().count()
        ));
    }
    Ok(())
}

/// What the app does with an opened backup: every file read, the index's
/// robot type, and the index rewrite it does when it leaves a module out of
/// an export. `Err` when that rewrite refuses a module the backup lists.
pub fn exercise(backup: &Irc5Backup) -> Result<(), String> {
    let paths: Vec<String> = backup.file_paths().map(str::to_owned).collect();
    for p in &paths {
        let _ = backup.file(p);
    }
    let _ = backup.info().robot_type();
    let modules: Vec<String> = backup
        .tasks()
        .iter()
        .flat_map(|t| t.modules.iter().map(|m| m.path.clone()))
        .take(1)
        .collect();
    match backup.without_files(&modules) {
        Ok(_) => Ok(()),
        Err(e) => Err(format!("leaving out a module the backup lists failed: {e}")),
    }
}

/// A refusal must name the format and say where: for the archive, which
/// entry (or the path at fault); for a backup, the file it is about.
pub fn check_message(target: Target, message: &str) -> Result<(), String> {
    if message.trim().is_empty() {
        return Err("an empty error message".to_owned());
    }
    for artefact in ["Some(", "None", "Ok(", "Err(", "panicked", "unwrap"] {
        if message.contains(artefact) {
            return Err(format!(
                "a debug artefact {artefact:?} in the error: {message:?}"
            ));
        }
    }
    let lower = message.to_ascii_lowercase();
    let names_format = match target {
        Target::Tar => lower.contains("tar"),
        Target::Irc5 => lower.contains("tar") || lower.contains("backup"),
        Target::Osbackup => lower.contains("station backup"),
        Target::Cfg | Target::Backinfo => true,
    };
    if !names_format {
        return Err(format!(
            "a {} error that does not name the format: {message:?}",
            target.name()
        ));
    }
    // The station backup says where with a byte offset.
    let says_where = match target {
        Target::Osbackup => lower.contains("byte"),
        _ => lower.contains("entry") || lower.contains("fuzz.tar"),
    };
    if target == Target::Osbackup && message.chars().count() > MAX_MESSAGE_CHARS {
        return Err(format!(
            "an osbackup error of {} characters: {message:?}",
            message.chars().count()
        ));
    }
    if !says_where {
        return Err(format!(
            "a {} error that does not say which entry or file: {message:?}",
            target.name()
        ));
    }
    Ok(())
}

/// A synthetic backup index in the layout of a RobotWare 6.10
/// `BACKINFO/backinfo.txt` (invented values, as in the crate's tests).
pub const INDEX: &str = "#\r\n# Generated backup file, do not edit.\r\n#\r\n\
    >>SYSTEM_ID:\r\n9999-000001\r\n\r\n\
    >>PRODUCTS_ID:\r\nRobotWare Version: 6.10.01.00\r\n\r\n  English\r\n  \
    IRB 4600-40/2.55 Type C\r\n\r\n\
    >>HOME:\r\nAll public files and directories\r\n\r\n\
    >>SYSPAR:\r\nSYS.cfg\r\nEIO.cfg\r\n\r\n\r\n\
    >>TASK1: (T_ROB1,,)\r\nPROGMOD\\Cuts.mod @ \r\nSYSMOD\\user.sys @ \r\n\r\n\
    >>TASK2: (T_ROB2,,)\r\nPROGMOD\\Other.mod @ \r\n\r\n>>EOF:\r\n";

/// The part of [`INDEX`] that ends with the system id: a mutation after it
/// cannot change the id read.
pub fn index_prefix() -> &'static str {
    let end = INDEX
        .find("9999-000001\r\n")
        .map_or(0, |at| at + "9999-000001\r\n".len());
    INDEX.get(..end).unwrap_or_default()
}

/// The `EIO.cfg` seed: a first signal that ends with a blank line (the
/// known-good part), then more types and instances.
pub fn cfg_text() -> String {
    format!("{}{}", cfg_prefix(), CFG_TAIL)
}

/// The known-good start of [`cfg_text`].
pub fn cfg_prefix() -> &'static str {
    "EIO:CFG_1.0:6:1::\r\n#\r\nEIO_SIGNAL:\r\n\r\n\
     \x20     -Name \"doLamp\" -SignalType \"DO\" -Device \"Box1\"\\\r\n\
     \x20     -DeviceMap \"0\" -Access \"All\"\r\n\r\n"
}

/// The first signal of [`cfg_prefix`], as it must read.
pub fn cfg_first_signal() -> CfgInstance {
    let attr = |k: &str, v: &str| (k.to_owned(), Some(v.to_owned()));
    CfgInstance {
        attrs: vec![
            attr("Name", "doLamp"),
            attr("SignalType", "DO"),
            attr("Device", "Box1"),
            attr("DeviceMap", "0"),
            attr("Access", "All"),
        ],
        line: 5,
    }
}

const CFG_TAIL: &str = "\x20     -Name \"diReady\" -SignalType \"DI\" -Device \"Box1\" -Label \"ready\"\\\r\n\
    \x20     -DeviceMap \"1\" -Invert\r\n\r\n\
    \x20     -Name \"aoFlow\" -SignalType \"AO\" -MinLog -10 -MaxLog 10\r\n\r\n\
    INDUSTRIAL_NETWORK:\r\n\r\n\
    \x20     -Name \"NetA\" -Connection \"LAN\"\\\r\n\
    \x20     -Label \"Net A\"\r\n";

const MODULE: &str = "MODULE Cuts\r\n  PROC main()\r\n    MoveJ p10, v1000, z50, tool0;\r\n  ENDPROC\r\nENDMODULE\r\n";

/// A synthetic backup as a `.tar`: the V7 layout of RobotStudio's archives,
/// or (`wrapped`) inside one folder with a path long enough for ustar.
pub fn backup_tar(wrapped: bool) -> Vec<u8> {
    let prefix = if wrapped {
        format!("{}/", "Backup_with_a_rather_long_folder_name_".repeat(2))
    } else {
        String::new()
    };
    let p = |s: &str| format!("{prefix}{s}");
    let cfg = cfg_text();
    let members: Vec<(String, Option<&[u8]>)> = vec![
        (p("BACKINFO/"), None),
        (p("BACKINFO/backinfo.txt"), Some(INDEX.as_bytes())),
        (p("RAPID/"), None),
        (p("RAPID/TASK1/PROGMOD/Cuts.mod"), Some(MODULE.as_bytes())),
        (
            p("RAPID/TASK1/SYSMOD/user.sys"),
            Some(b"%%%\r\nMODULE user(SYSMODULE)\r\nENDMODULE\r\n"),
        ),
        (
            p("RAPID/TASK2/PROGMOD/Other.mod"),
            Some(b"MODULE Other\r\nENDMODULE\r\n"),
        ),
        (p("SYSPAR/EIO.cfg"), Some(cfg.as_bytes())),
        (p("HOME/empty.txt"), Some(b"")),
    ];
    let borrowed: Vec<(&str, Option<&[u8]>)> = members
        .iter()
        .map(|(path, data)| (path.as_str(), *data))
        .collect();
    backup::tar::build(&borrowed).unwrap_or_default()
}

/// A synthetic station backup (format 1) in the layout the app writes:
/// eight members, one file whose length is not a multiple of 512, a
/// non-ASCII name and an empty folder.
pub fn station_backup() -> Vec<u8> {
    let header = osbackup::Header {
        version: 1,
        created_by: "OpenStation (seed)".to_owned(),
        robotware: Some("6.10.01".to_owned()),
        station: "Cell.ostation".to_owned(),
    };
    let mut station = b"{\"format\":\"openstation\",\"objects\":[".to_vec();
    station.resize(698, b' ');
    station.extend_from_slice(b"]}");
    let files: Vec<(String, Vec<u8>)> = vec![
        ("station/station.json".to_owned(), station),
        (
            "rapid/T_ROB1/Cuts.mod".to_owned(),
            MODULE.as_bytes().to_vec(),
        ),
        (
            "controller/Cell/BACKINFO/backinfo.txt".to_owned(),
            INDEX.as_bytes().to_vec(),
        ),
        (
            "controller/Cell/HOME/\u{d6}l.txt".to_owned(),
            b"x\r\n".to_vec(),
        ),
        (
            "settings/simulation.txt".to_owned(),
            b"entry: main\nspeed_override: 1\n".to_vec(),
        ),
    ];
    let dirs = vec!["controller/Cell/HOME/empty".to_owned()];
    osbackup::create(&header, &files, &dirs, &Limits::DEFAULT).unwrap_or_default()
}

/// The byte offsets of the tar headers in `archive`, walking it as a well-
/// formed archive (for hostile edits of header fields).
pub fn header_offsets(archive: &[u8]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(header) = archive.get(at..at + 512) {
        if header.iter().all(|&b| b == 0) {
            break;
        }
        out.push(at);
        let size = header
            .get(124..136)
            .map(|f| {
                f.iter()
                    .skip_while(|&&b| b == b' ')
                    .take_while(|b| b.is_ascii_digit())
                    .fold(0_usize, |n, &b| n * 8 + usize::from(b - b'0'))
            })
            .unwrap_or(0);
        at += 512 + size.div_ceil(512) * 512;
    }
    out
}

/// Write `value` into the header field at `field` of the header at `at`,
/// then a correct checksum, so the change gets past the checksum test.
pub fn set_header_field(
    archive: &mut [u8],
    at: usize,
    field: std::ops::Range<usize>,
    value: &[u8],
) {
    let Some(header) = archive.get_mut(at..at + 512) else {
        return;
    };
    if let Some(slot) = header.get_mut(field) {
        slot.fill(b' ');
        let n = value.len().min(slot.len());
        if let (Some(dst), Some(src)) = (slot.get_mut(..n), value.get(..n)) {
            dst.copy_from_slice(src);
        }
    }
    let sum: u64 = header
        .iter()
        .enumerate()
        .map(|(i, &b)| {
            if (148..156).contains(&i) {
                32
            } else {
                u64::from(b)
            }
        })
        .sum();
    let text = format!("{sum:06o}\0 ");
    if let Some(slot) = header.get_mut(148..156) {
        slot.copy_from_slice(text.as_bytes());
    }
}

const TAR_TOKENS: &[&str] = &[
    "\0",
    "/",
    "../",
    "..",
    "./",
    "C:",
    "\\",
    "BACKINFO/",
    "backinfo.txt",
    "RAPID/",
    "TASK1/",
    "PROGMOD/",
    "SYSMOD/",
    ".mod",
    ".sys",
    "ustar",
    "ustar\x0000",
    "77777777777",
    "00000000000",
    "     ",
    "L",
    "K",
    "x",
    "g",
    "5",
    "0",
    "7",
];

const OSBACKUP_TOKENS: &[&str] = &[
    "OSBACKUP.txt",
    "MANIFEST.sha256",
    "format: ",
    "openstation-station-backup",
    "version: ",
    "version: 2",
    "created-by: ",
    "robotware: ",
    "station: ",
    ": ",
    "\n",
    "  ",
    "%",
    "%25",
    "%C3%96",
    "%c3",
    "geometry/",
    ".json",
    "/",
    "../",
    "./",
    "CON",
    ":",
    "ustar\x0000",
    "0000644\0",
    "0000000\0",
    "15304621247\0",
    "00000000000\0",
    "\0 ",
    "0",
    "5",
    "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
];

const CFG_TOKENS: &[&str] = &[
    "EIO:CFG_1.0:6:1::",
    "EIO_SIGNAL:",
    "INDUSTRIAL_NETWORK:",
    "-Name",
    "-SignalType",
    "\"DO\"",
    "\"",
    "\\",
    "\\\r\n",
    "\r\n",
    "\r\n\r\n",
    "#",
    "-",
    "-10",
    ":",
    "      ",
];

const BACKINFO_TOKENS: &[&str] = &[
    ">>",
    ">>SYSTEM_ID:",
    ">>PRODUCTS_ID:",
    ">>TASK1: (",
    ">>TASK3: (T_ROB3,,)",
    ">>EOF:",
    "RobotWare Version:",
    "PROGMOD\\",
    " @ ",
    "@",
    "(",
    ")",
    ",",
    ":",
    "\r\n",
    "#",
];
