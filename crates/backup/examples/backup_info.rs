//! Summarize a controller backup (folder or `.tar`) without printing
//! anything that identifies the cell: tasks, module files and sizes, the
//! RobotWare version and robot type — never the system id.
//!
//! With `--roundtrip`, also re-emit the backup unchanged into a temporary
//! location and check the result: a `.tar` must come back byte-identical,
//! a folder file-for-file identical. Exit code 0 on success, 1 on a
//! failure, 2 on a usage error.

#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use backup::irc5::{Irc5Backup, ModuleKind, SourceKind};

const USAGE: &str = "usage: backup_info <backup-folder-or-tar> [--roundtrip]";

fn main() -> ExitCode {
    let mut path: Option<PathBuf> = None;
    let mut roundtrip = false;
    for arg in std::env::args_os().skip(1) {
        if arg == "--roundtrip" {
            roundtrip = true;
        } else if path.is_none() {
            path = Some(PathBuf::from(arg));
        } else {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    }
    let Some(path) = path else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let backup = match Irc5Backup::open(&path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let kind = match backup.kind() {
        SourceKind::Directory => "folder",
        SourceKind::Tar => "tar archive",
    };
    let info = backup.info();
    println!("source: {kind}, {} files", backup.file_paths().count());
    println!(
        "RobotWare: {}",
        info.robotware_version.as_deref().unwrap_or("(not stated)")
    );
    println!("robot: {}", info.robot_type().unwrap_or("(not stated)"));
    println!(
        "system id: {}",
        if info.system_id.is_some() {
            "present (not shown)"
        } else {
            "absent"
        }
    );
    for task in backup.tasks() {
        println!(
            "task {} ({}): {} module(s)",
            task.dir,
            task.name,
            task.modules.len()
        );
        for module in &task.modules {
            let size = backup.file(&module.path).map_or(0, <[u8]>::len);
            let kind = match module.kind {
                ModuleKind::Program => "program",
                ModuleKind::System => "system",
            };
            println!("  {kind:<7} {:>8} bytes  {}", size, module.path);
        }
        for missing in &task.missing {
            println!("  MISSING (listed in the index, not in the backup): {missing}");
        }
    }
    if roundtrip {
        return match check_roundtrip(&backup, &path) {
            Ok(message) => {
                println!("roundtrip: {message}");
                ExitCode::SUCCESS
            }
            Err(message) => {
                eprintln!("roundtrip FAILED: {message}");
                ExitCode::FAILURE
            }
        };
    }
    ExitCode::SUCCESS
}

fn check_roundtrip(backup: &Irc5Backup, source: &Path) -> Result<String, String> {
    let scratch = std::env::temp_dir().join(format!(
        "openstation-backup-roundtrip-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;
    let nothing = BTreeMap::new();
    let outcome = (|| match backup.kind() {
        SourceKind::Tar => {
            let dest = scratch.join("copy.tar");
            backup
                .export_tar(&dest, &nothing)
                .map_err(|e| e.to_string())?;
            let original = std::fs::read(source).map_err(|e| e.to_string())?;
            let copy = std::fs::read(&dest).map_err(|e| e.to_string())?;
            if original == copy {
                Ok(format!(
                    "the re-emitted archive is byte-identical ({} bytes)",
                    copy.len()
                ))
            } else {
                Err("the re-emitted archive differs from the original".to_owned())
            }
        }
        SourceKind::Directory => {
            let dest = scratch.join("copy");
            backup
                .export_dir(&dest, &nothing)
                .map_err(|e| e.to_string())?;
            let copy = Irc5Backup::open(&dest).map_err(|e| e.to_string())?;
            let mut compared = 0usize;
            for file in backup.file_paths() {
                if copy.file(file) != backup.file(file) {
                    return Err(format!("{file} differs after the copy"));
                }
                compared += 1;
            }
            if copy.file_paths().count() != compared {
                return Err("the copy has a different number of files".to_owned());
            }
            Ok(format!("all {compared} files are identical in the copy"))
        }
    })();
    let _ = std::fs::remove_dir_all(&scratch);
    outcome
}
