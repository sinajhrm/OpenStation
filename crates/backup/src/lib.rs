//! Station backup: archive create, verify, restore.
//!
//! # Contract
//!
//! Creates portable station archives, verifies them (content hashes,
//! schema-version compatibility), and restores them byte-faithfully. A backup
//! that cannot be verified is reported as such — never silently accepted.
//!
//! Robustness bar (`docs/quality.md`): archive extraction is guarded against
//! zip-slip and size bombs; restore is atomic (no half-restored station on
//! failure).
//!
//! Honesty boundary: this crate produces OpenStation archives. Bit-perfect
//! RobotWare `.backup` production is explicitly out of scope
//! (`docs/charter.md`); any RobotWare-compatibility surface is defined in M7.
//!
//! UI-agnostic: no rendering or windowing dependency may ever appear here.
//!
//! # M7-slice status
//!
//! First working slice: [`sha256`] (own FIPS 180-4 implementation, pinned
//! by the NIST known-answer tests — no external dependency) and
//! [`package`] — create / verify / restore of a manifest-hashed file
//! package (`MANIFEST.sha256`, one line per file). Verification names the
//! exact file a single flipped byte lands in; restore verifies first and
//! is atomic through [`restore`], the one folder-level atomic writer
//! (staged copy, journal, swap, recovery). Every path from an archive or a
//! manifest that is written to disk goes through [`safe_path`] first
//! (traversal, Windows-reserved names and characters, case collisions,
//! size and count caps). The app uses this for controller transfer packages
//! (RAPID module in the `RAPID/TASK1/PROGMOD` layout observed in real
//! IRC5 backups) — which are, per the honesty boundary, OpenStation
//! packages, **not** RobotWare `.backup` archives, and say so in their
//! label.
//!
//! [`osbackup`] is the station backup format 1 (`.osbackup`): one tar file
//! with canonical headers, a frozen SHA-256 manifest as its last member,
//! and one verification path that names the region and byte offset of any
//! changed byte. What a station backup holds is the app's choice; the
//! commands that make and restore one come later in M7.
//!
//! Hashes come from the shared `codec` crate (decision D11); the older
//! private [`sha256`] module stays until it is moved there.
//!
//! # Controller backups (user decision 2026-12-04, fourth round)
//!
//! [`irc5`] reads a RobotWare 6 controller backup — an extracted folder or
//! the `.tar` RobotStudio writes ([`tar`], own reader, no dependency) — and
//! re-emits it with chosen files replaced and every other byte unchanged.
//! That is the whole RobotWare-compatibility surface: OpenStation edits a
//! backup the user already has; it still never fabricates one. [`cfg`]
//! reads its configuration files (`SYSPAR/*.cfg`) for checks; it never
//! writes them.

pub mod cfg;
pub mod irc5;
pub mod osbackup;
pub mod package;
pub mod restore;
pub mod safe_path;
pub mod sha256;
pub mod tar;

/// This crate's version as compiled into the binary.
#[must_use]
pub fn crate_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_nonempty() {
        assert!(!super::crate_version().is_empty());
    }
}
