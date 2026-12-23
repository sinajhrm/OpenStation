# Glossary

**Read when:** an unfamiliar domain term appears; before writing anything that names robot concepts.
**Related:** [references.md](references.md) · [charter.md](charter.md)

- **RAPID** — ABB's robot programming language; structured in tasks → modules → routines (PROC/FUNC/TRAP).
- **robtarget / jointtarget** — RAPID data types for a Cartesian target (position + orientation + config + external axes) and a joint-space target.
- **tooldata / TCP** — tool definition; the Tool Center Point is the point the robot path refers to.
- **wobjdata / wobj** — work-object coordinate frame a move is programmed relative to.
- **zonedata** — corner-zone blending between moves (`z5…z200`, or `fine` = stop).
- **Configuration (c1–c4)** — arm configuration flags used to disambiguate IK solutions; `ConfJ`/`ConfL` control their enforcement.
- **Singularity** — wrist / shoulder / elbow configurations where Cartesian motion degenerates.
- **PP** — program pointer (PP-to-main, PP-to-cursor as in RobotStudio).
- **VC / OpenVC** — virtual controller; this project's built-in RAPID interpreter (M4).
- **RWS** — Robot Web Services, ABB's REST API on IRC5 / OmniCore controllers.
- **IRC5 / OmniCore** — ABB controller families.
- **IR** — *this project's* language-neutral intermediate representation (`program-ir`; see [architecture.md](architecture.md)). Not to be confused with any other IR.
- **ADR** — architecture decision record, stored in [decisions.md](decisions.md).
- **Test hook** — the scriptable automation interface the UI must expose from M0 (see [architecture.md](architecture.md)).
