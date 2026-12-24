# M7 — Backups & Portability

**Status:** slices done (2026-12-04, extended since) — `backup` crate (SHA-256 manifests, verify and restore with tamper naming), program package export, the controller-backup loop (open, edit, simulate and write back RobotWare 6 backups); open: the north-star restore E2E, the tamper acceptance test linked to this box, a controller restoring an edited backup [UNVERIFIED] (A29), the MOC.cfg names for ABB's own robots and MultiMove (A-moc; since 2026-12-24 the robot base is read from MOC.cfg, M7-a4, and A32 covers only a MOC.cfg that sets no base); 2026-12-24 (round 5): extraction hardening, one path checker before every write of a backup folder or package (M7-a1); 2026-12-24 (round 6), libraries: the station backup format 1 (M7-a2) and the atomic restore engine (M7-a3), no command or window yet (M7-a5 to M7-a8); 2026-12-24 (round 8): the transfer package in the controller layout (`TRANSFER.txt`, modules CR LF ISO 8859-1, `.pgf`, station file; station and opened backup), `export.package` and `backup::package::transfer_list` for M6-c2's upload (M7-a7, SC-M7-01 extended; a controller loading it [UNVERIFIED], A29, A38) — see [../roadmap.md](../roadmap.md) · **Depends on:** M4, M6 · **Blocks:** release
**Read with:** [../north-star.md](../north-star.md) · [../testing.md](../testing.md) · [../quality.md](../quality.md) (security: archive hardening)

Goal: the user's "downloadable backups usable on other controllers".

## Scope

- **Station backup:** a single versioned archive — station JSON, geometry (content-hashed), RAPID modules, controller settings, manifest with SHA-256 per file. Create / verify / restore; restore is atomic (complete or untouched, never half-applied).
- **Controller transfer package:** export the RAPID modules in the disk layout a real controller accepts for upload via RWS (the path already E2E-tested in [m6-controller-comms.md](m6-controller-comms.md)), plus a full OpenStation archive for other OpenStation instances.
- **Honesty boundary — important:** do NOT claim to produce a bit-perfect RobotWare `.backup`; that requires real hardware to validate. Produce the verifiable artifacts above and document exactly what is and is not included in the user guide.

## Acceptance

- [ ] E2E: backup → wipe workspace → restore → run the north-star demo ([../north-star.md](../north-star.md)) → execution log is hash-identical to the pre-backup run.
- [ ] A tampered archive (one flipped byte) is detected and rejected with a precise message. — *2026-12-24 (M7-a2): the station backup format 1 (`.osbackup`) exists as a library: every offset of a 7 168-byte backup, flipped with XOR 0x01, 0x20 and 0xFF, is refused, each refusal naming the station backup and a byte (`osbackup::tests::every_single_flipped_byte_is_rejected`), and each region gives its own message (`osbackup::tests::each_region_gives_its_message`). Unit-level proof only: the box is ticked by SC-M7-20, through the `backup.*` commands (M7-a5, M7-a6).*
