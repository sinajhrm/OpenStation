//! Commands that describe the station (M8): what an AI client — or a
//! person at the Command line — reads before it changes anything.
//!
//! - `overview`: the robot, parts with their sizes and top faces, work
//!   objects, paths, targets, the selection, an opened backup;
//! - `find`: things whose names are like a word ("table", "plate"),
//!   best first;
//! - `describe`: one thing in detail (a part's faces and holes, a path's
//!   moves, a target's users);
//! - `rapid.read` / `rapid.write`: the RAPID of the station program or of
//!   a backup's module.

use super::{ApiError, Args, Ctx, Outcome};
use crate::faces::{self, Side};
use crate::state::AppState;
use glam::DVec3;
use station_model::scene::{ObjectId, ObjectKind, Pose};

/// Most items listed in one group of the overview.
const MAX_LISTED: usize = 60;

fn p3(v: DVec3) -> String {
    format!("({:.1}, {:.1}, {:.1})", v.x, v.y, v.z)
}

fn rot(p: Pose) -> String {
    let (z, y, x) = p.rotation.to_euler(glam::EulerRot::ZYX);
    format!(
        "r [{:.1}, {:.1}, {:.1}] deg",
        x.to_degrees(),
        y.to_degrees(),
        z.to_degrees()
    )
}

fn kind_word(k: ObjectKind) -> &'static str {
    match k {
        ObjectKind::Part => "part",
        ObjectKind::Fixture => "fixture",
        ObjectKind::Obstacle => "obstacle",
        ObjectKind::WorkObject => "work object",
        ObjectKind::Tool => "tool",
        ObjectKind::Robot | ObjectKind::RobotLink => "robot",
    }
}

/// The parts, fixtures and obstacles (not the robot, its tool or work
/// objects).
fn solid(k: ObjectKind) -> bool {
    matches!(
        k,
        ObjectKind::Part | ObjectKind::Fixture | ObjectKind::Obstacle
    )
}

/// One line about a part: kind, size, top face, world box, holes.
fn part_line(s: &AppState, id: ObjectId) -> Option<String> {
    let o = s.station.object(id)?;
    let mut line = format!("{} — {}", o.name, kind_word(o.kind));
    if let Some((lo, hi)) = faces::world_bounds(&s.station, id) {
        let d = hi - lo;
        line.push_str(&format!(
            ", {:.1} × {:.1} × {:.1} mm (world box {} … {})",
            d.x,
            d.y,
            d.z,
            p3(lo),
            p3(hi)
        ));
        if let Some(top) = faces::face_frame(&s.station, id, Side::Top) {
            line.push_str(&format!(", top face centre {}", p3(top.translation)));
        }
    }
    let holes = o.mesh.map_or(0, |m| s.station.circles(m).len());
    if holes > 0 {
        line.push_str(&format!(", {holes} exact circles (holes/rims)"));
    }
    if let Some(parent) = o.parent.and_then(|p| s.station.object(p)) {
        line.push_str(&format!(", on {}", parent.name));
    }
    Some(line)
}

/// `overview`.
pub(super) fn overview(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = &ctx.app.state;
    let mut rows = Vec::new();
    rows.push(format!(
        "station: {}{} — lengths in mm, angles in degrees; teaching and measuring frame: {}",
        s.station_name.as_deref().unwrap_or("(unnamed)"),
        s.station_path
            .as_ref()
            .map_or_else(String::new, |p| format!(" ({})", p.display())),
        s.frame_label(s.work_frame)
    ));
    if let Some(r) = &s.robot {
        let base = s
            .station
            .world_pose(r.base)
            .map_or_else(|| "?".to_owned(), |p| p3(p.translation));
        rows.push(format!(
            "robot: {}, tool {}, base at {base}",
            r.model.name,
            r.tool
                .as_ref()
                .map_or("tool0 (the flange)", |t| t.name.as_str())
        ));
    }
    let parts: Vec<ObjectId> = s
        .station
        .objects()
        .iter()
        .filter(|o| solid(o.kind))
        .map(|o| o.id)
        .collect();
    rows.push(format!("parts and fixtures ({}):", parts.len()));
    for id in parts.iter().take(MAX_LISTED) {
        if let Some(l) = part_line(s, *id) {
            rows.push(format!("  {l}"));
        }
    }
    let wobjs: Vec<&station_model::scene::StationObject> = s
        .station
        .objects()
        .iter()
        .filter(|o| o.kind == ObjectKind::WorkObject)
        .collect();
    if !wobjs.is_empty() {
        rows.push(format!("work objects ({}):", wobjs.len()));
        for o in wobjs.iter().take(MAX_LISTED) {
            let at = s.station.world_pose(o.id).unwrap_or(Pose::IDENTITY);
            let on = o
                .parent
                .and_then(|p| s.station.object(p))
                .map_or_else(String::new, |p| format!(", on {}", p.name));
            rows.push(format!(
                "  {} at {}, {}{on}",
                o.name,
                p3(at.translation),
                rot(at)
            ));
        }
    }
    if let Some(cell) = &s.cell {
        rows.push(format!(
            "backup open: RobotWare {}, {} modules, {} routines, {} targets, {} work objects, {} tools",
            cell.robotware.as_deref().unwrap_or("?"),
            cell.modules.len(),
            cell.build.routines.len(),
            cell.build.targets.len(),
            cell.build.frames.len(),
            cell.build.tools.len()
        ));
        let mods: Vec<&str> = cell.modules.iter().map(|m| m.file_name.as_str()).collect();
        rows.push(format!("  modules: {}", mods.join(", ")));
        rows.push(format!("routines ({}):", cell.build.routines.len()));
        for (i, r) in cell.build.routines.iter().enumerate().take(MAX_LISTED) {
            rows.push(format!(
                "  {} — {} moves, {}{}",
                r.name,
                r.moves.len(),
                crate::program_ops::format_length(crate::program_ops::cell_routine_length_mm(
                    &cell.build,
                    i
                )),
                if r.calls.is_empty() {
                    String::new()
                } else {
                    format!(", calls {}", r.calls.join(", "))
                }
            ));
        }
        rows.push(format!("work objects ({}):", cell.build.frames.len()));
        for f in cell.build.frames.iter().take(MAX_LISTED) {
            rows.push(format!(
                "  {} at {}, {}",
                f.name,
                p3(f.world.translation),
                rot(f.world)
            ));
        }
        rows.push(format!("targets ({}):", cell.build.targets.len()));
        for t in cell.build.targets.iter().take(MAX_LISTED) {
            let at = t
                .world
                .map_or_else(|| "?".to_owned(), |w| p3(w.translation));
            rows.push(format!("  {} at {at}", t.name));
        }
        if cell.build.targets.len() > MAX_LISTED {
            rows.push(format!(
                "  … {} more",
                cell.build.targets.len() - MAX_LISTED
            ));
        }
    } else {
        rows.push(format!("paths ({}):", s.program.paths.len()));
        for (i, p) in s.program.paths.iter().enumerate().take(MAX_LISTED) {
            let wobjs: Vec<String> = s
                .path_targets(i)
                .into_iter()
                .filter_map(|t| s.station.targets().iter().find(|x| x.id == t))
                .filter_map(|t| t.frame.and_then(|f| s.station.object(f)))
                .map(|o| o.name.clone())
                .fold(Vec::new(), |mut v, n| {
                    if !v.contains(&n) {
                        v.push(n);
                    }
                    v
                });
            rows.push(format!(
                "  {} — {} moves, {}{}{}{}",
                p.name,
                p.rows.len(),
                crate::program_ops::format_length(crate::program_ops::station_path_length_mm(s, i)),
                if s.program.in_main(i) {
                    ", called from main"
                } else {
                    ""
                },
                if wobjs.is_empty() {
                    String::new()
                } else {
                    format!(", targets in {}", wobjs.join(", "))
                },
                if p.calls.is_empty() {
                    String::new()
                } else {
                    format!(", calls {} path(s)", p.calls.len())
                }
            ));
        }
        let targets = s.station.targets();
        rows.push(format!("targets ({}):", targets.len()));
        for t in targets.iter().take(MAX_LISTED) {
            let at = s
                .station
                .target_world_pose(t.id)
                .map_or_else(|| "?".to_owned(), |w| p3(w.translation));
            let wobj = t
                .frame
                .and_then(|f| s.station.object(f))
                .map_or_else(String::new, |o| format!(" in {}", o.name));
            rows.push(format!("  {} at {at}{wobj}", t.name));
        }
        if targets.len() > MAX_LISTED {
            rows.push(format!("  … {} more", targets.len() - MAX_LISTED));
        }
    }
    let sel = selection_words(s);
    rows.push(format!(
        "selected: {}",
        if sel.is_empty() {
            "nothing".to_owned()
        } else {
            sel.join(", ")
        }
    ));
    rows.push(
        "frames for align/place/move: world, wobj, own, any target, work object or part, \
         and Part.top / Part.bottom / Part.+x / Part.-x / Part.+y / Part.-y / Part.center / \
         Part.largest (a frame on that face, Z out of it)"
            .to_owned(),
    );
    Ok(Outcome {
        message: format!(
            "{} parts, {} {}",
            parts.len(),
            if s.cell.is_some() {
                s.cell.as_ref().map_or(0, |c| c.build.routines.len())
            } else {
                s.program.paths.len()
            },
            if s.cell.is_some() {
                "routines"
            } else {
                "paths"
            }
        ),
        rows,
        reloaded: false,
    })
}

fn selection_words(s: &AppState) -> Vec<String> {
    let mut out = Vec::new();
    let sel = &s.selection;
    for o in sel.objects.iter().chain(s.selected.iter()) {
        if let Some(obj) = s.station.object(*o) {
            let n = obj.name.clone();
            if !out.contains(&n) {
                out.push(n);
            }
        }
    }
    for t in &sel.targets {
        if let Some(tt) = s.station.targets().iter().find(|x| x.id == *t) {
            out.push(tt.name.clone());
        }
    }
    for p in &sel.paths {
        if let Some(pp) = s.program.paths.get(*p) {
            out.push(pp.name.clone());
        }
    }
    if let Some(cell) = &s.cell {
        for t in &sel.cell_targets {
            if let Some(tt) = cell.build.targets.get(*t) {
                out.push(tt.name.clone());
            }
        }
        for r in &sel.cell_routines {
            if let Some(rr) = cell.build.routines.get(*r) {
                out.push(rr.name.clone());
            }
        }
    }
    out
}

/// `find`.
pub(super) fn find(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let text = a.need("text")?;
    let kind = a.text("kind");
    let found = crate::agent::fuzzy::rank(&ctx.app.state, text, kind);
    if found.is_empty() {
        return Ok(Outcome::say(format!("nothing is named like {text}")));
    }
    let rows: Vec<String> = found
        .iter()
        .take(12)
        .map(|c| format!("{} {} ({:.0} %)", c.kind, c.name, c.score * 100.0))
        .collect();
    Ok(Outcome {
        message: format!(
            "{} — best: {} {}",
            if found.len() == 1 {
                "1 match".to_owned()
            } else {
                format!("{} matches", found.len())
            },
            found[0].kind,
            found[0].name
        ),
        rows,
        reloaded: false,
    })
}

/// `describe`.
pub(super) fn describe(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = &ctx.app.state;
    let name = a.need("name")?;
    let mut rows = Vec::new();
    // A part, fixture or work object of the station.
    if let Ok(id) = s.object_by_name(name)
        && let Some(o) = s.station.object(id)
    {
        let at = s.station.world_pose(id).unwrap_or(Pose::IDENTITY);
        rows.push(format!(
            "{} — {} at {}, {}",
            o.name,
            kind_word(o.kind),
            p3(at.translation),
            rot(at)
        ));
        if let Some(l) = part_line(s, id) {
            rows.push(l);
        }
        let fs = faces::faces(&s.station, id);
        if !fs.is_empty() {
            rows.push(format!("flat faces ({}), largest first:", fs.len()));
            for f in fs.iter().take(12) {
                rows.push(format!(
                    "  normal {} centre {} area {:.0} square mm{}",
                    p3(f.normal),
                    p3(f.centre),
                    f.area,
                    facing_word(f.normal)
                ));
            }
        }
        for side in Side::ALL {
            if let Some(p) = faces::face_frame(&s.station, id, side) {
                rows.push(format!(
                    "frame {}.{} at {}, {}",
                    o.name,
                    side.word(),
                    p3(p.translation),
                    rot(p)
                ));
            }
        }
        if let Some(m) = o.mesh {
            for (i, c) in s.station.circles(m).iter().enumerate().take(24) {
                let w = at.transform_point(c.centre);
                rows.push(format!(
                    "  circle {}: centre {} Ø {:.2} mm",
                    i + 1,
                    p3(w),
                    c.radius * 2.0
                ));
            }
        }
        let on: Vec<&str> = s
            .station
            .targets()
            .iter()
            .filter(|t| t.frame == Some(id))
            .map(|t| t.name.as_str())
            .collect();
        if !on.is_empty() {
            rows.push(format!("targets in it: {}", on.join(", ")));
        }
        return Ok(Outcome {
            message: rows[0].clone(),
            rows,
            reloaded: false,
        });
    }
    if let Some(cell) = &s.cell {
        if let Some(r) = cell
            .build
            .routines
            .iter()
            .position(|r| r.name.eq_ignore_ascii_case(name))
        {
            let rt = &cell.build.routines[r];
            rows.push(format!("routine {} — {} moves", rt.name, rt.moves.len()));
            for (k, m) in cell.build.moves[rt.moves.clone()].iter().enumerate() {
                rows.push(format!(
                    "  {} {:?} {} {} {} {}",
                    k + 1,
                    m.kind,
                    m.target_label,
                    m.speed,
                    m.zone,
                    m.tool
                ));
            }
            if !rt.calls.is_empty() {
                rows.push(format!("calls: {}", rt.calls.join(", ")));
            }
            return Ok(Outcome {
                message: rows[0].clone(),
                rows,
                reloaded: false,
            });
        }
        if let Some(i) = cell.build.target_by_name(name) {
            let t = &cell.build.targets[i];
            let at = t.world.map_or_else(
                || "?".to_owned(),
                |w| format!("{}, {}", p3(w.translation), rot(w)),
            );
            rows.push(format!("target {} at {at} (world)", t.name));
            rows.push(format!(
                "robconf [{}, {}, {}, {}], used {} time(s)",
                t.robconf[0], t.robconf[1], t.robconf[2], t.robconf[3], t.uses
            ));
            return Ok(Outcome {
                message: rows[0].clone(),
                rows,
                reloaded: false,
            });
        }
        if let Some(f) = cell
            .build
            .frames
            .iter()
            .find(|f| f.name.eq_ignore_ascii_case(name))
        {
            rows.push(format!(
                "work object {} at {}, {} (world)",
                f.name,
                p3(f.world.translation),
                rot(f.world)
            ));
            return Ok(Outcome {
                message: rows[0].clone(),
                rows,
                reloaded: false,
            });
        }
    }
    if let Some(p) = s
        .program
        .paths
        .iter()
        .position(|p| p.name.eq_ignore_ascii_case(name))
    {
        let path = &s.program.paths[p];
        rows.push(format!(
            "path {} — {} moves, {}{}",
            path.name,
            path.rows.len(),
            crate::program_ops::format_length(crate::program_ops::station_path_length_mm(s, p)),
            if s.program.in_main(p) {
                ", called from main"
            } else {
                ""
            }
        ));
        for (k, r) in path.rows.iter().enumerate() {
            let t = s
                .station
                .targets()
                .iter()
                .find(|x| x.id == r.target)
                .map_or("?", |t| t.name.as_str());
            rows.push(format!(
                "  {} {:?} {t} {} {}",
                k + 1,
                r.kind,
                r.speed,
                r.zone
            ));
        }
        return Ok(Outcome {
            message: rows[0].clone(),
            rows,
            reloaded: false,
        });
    }
    if let Some(t) = s.target_by_name(name) {
        let w = s.station.target_world_pose(t).unwrap_or(Pose::IDENTITY);
        rows.push(format!(
            "target {name} at {}, {} (world)",
            p3(w.translation),
            rot(w)
        ));
        let users: Vec<String> = s
            .program
            .paths
            .iter()
            .flat_map(|p| {
                p.rows
                    .iter()
                    .enumerate()
                    .filter(move |(_, r)| r.target == t)
                    .map(move |(k, _)| format!("{}:{}", p.name, k + 1))
            })
            .collect();
        rows.push(if users.is_empty() {
            "no move goes to it".to_owned()
        } else {
            format!("moves to it: {}", users.join(", "))
        });
        return Ok(Outcome {
            message: rows[0].clone(),
            rows,
            reloaded: false,
        });
    }
    Err(ApiError::unknown_name(
        name,
        format!("nothing is named {name} (find text={name} lists what is named like it)"),
    ))
}

fn facing_word(n: DVec3) -> &'static str {
    let dirs = [
        (DVec3::Z, " — faces up (top)"),
        (DVec3::NEG_Z, " — faces down (bottom)"),
        (DVec3::X, " — faces +X"),
        (DVec3::NEG_X, " — faces −X"),
        (DVec3::Y, " — faces +Y"),
        (DVec3::NEG_Y, " — faces −Y"),
    ];
    dirs.iter()
        .find(|(d, _)| n.dot(*d) > 0.996)
        .map_or("", |(_, w)| w)
}

/// The backup module a name means (its file name, with or without the
/// extension, or its MODULE name).
fn module_index(cell: &crate::imported::ImportedCell, m: &str) -> Option<usize> {
    cell.modules.iter().position(|x| {
        x.file_name.eq_ignore_ascii_case(m)
            || x.file_name
                .rsplit_once('.')
                .is_some_and(|(stem, _)| stem.eq_ignore_ascii_case(m))
            || module_name(&x.text).is_some_and(|n| n.eq_ignore_ascii_case(m))
    })
}

/// The name after `MODULE` in a module's text.
pub(crate) fn module_name(text: &str) -> Option<&str> {
    text.lines().find_map(|l| {
        let t = l.trim_start();
        let rest = t
            .get(..6)
            .filter(|w| w.eq_ignore_ascii_case("MODULE"))
            .map(|_| &t[6..])?;
        rest.split(|c: char| c.is_whitespace() || c == '(')
            .find(|w| !w.is_empty())
    })
}

/// `rapid.read`.
pub(super) fn rapid_read(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let s = &ctx.app.state;
    if let Some(cell) = &s.cell {
        let Some(m) = a.text("module") else {
            let rows: Vec<String> = cell
                .modules
                .iter()
                .map(|m| format!("{} ({} lines)", m.file_name, m.text.lines().count()))
                .collect();
            return Ok(Outcome {
                message: format!("{} modules (module=<name> reads one)", rows.len()),
                rows,
                reloaded: false,
            });
        };
        let i = module_index(cell, m)
            .ok_or_else(|| ApiError::unknown_name(m, format!("the backup has no module {m}")))?;
        let text = &cell.modules[i].text;
        return Ok(Outcome {
            message: format!(
                "{} ({} lines)",
                cell.modules[i].file_name,
                text.lines().count()
            ),
            rows: text.lines().map(str::to_owned).collect(),
            reloaded: false,
        });
    }
    let text = match &s.rapid {
        Some(code) => code.text.clone(),
        None => crate::program::generate_source(&s.station, s.robot.as_ref(), &s.program)
            .map_err(|e| ApiError::new(e.to_string()))?,
    };
    Ok(Outcome {
        message: format!(
            "the station program's RAPID ({} lines{})",
            text.lines().count(),
            if s.rapid.is_some() {
                ""
            } else {
                ", written from the paths now"
            }
        ),
        rows: text.lines().map(str::to_owned).collect(),
        reloaded: false,
    })
}

/// `rapid.write`.
pub(super) fn rapid_write(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let text = a.need("text")?.replace("\r\n", "\n");
    let s = &mut ctx.app.state;
    if s.cell.is_some() {
        let m = a.need("module")?;
        let i = s
            .cell
            .as_ref()
            .and_then(|c| module_index(c, m))
            .ok_or_else(|| ApiError::unknown_name(m, format!("the backup has no module {m}")))?;
        let n = text.lines().count();
        s.edit_backup(|c| c.set_module_text(i, text))?;
        return Ok(Outcome::say(format!(
            "module {m} written ({n} lines) and built"
        )));
    }
    let done = s.sync_from_code(&text).map_err(ApiError::new)?;
    Ok(Outcome::say(format!(
        "the RAPID is now the station's program: {}",
        done.summary()
    )))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use crate::api::{Call, Ctx, run};
    use crate::hook::AppAutomation;

    fn go(app: &mut AppAutomation, line: &str) -> crate::api::Outcome {
        let mut ctx = Ctx {
            app,
            settings: None,
        };
        run(&mut ctx, &Call::parse(line).unwrap()).unwrap()
    }

    #[test]
    fn the_station_is_described_found_and_its_rapid_read() {
        let mut app = AppAutomation::new(crate::state::AppState::demo());
        let o = go(&mut app, "overview");
        let all = o.rows.join("\n");
        assert!(
            all.contains("Table — fixture, 800.0 × 600.0 × 720.0 mm"),
            "{all}"
        );
        assert!(
            all.contains("top face centre (1600.0, 0.0, 720.0)"),
            "{all}"
        );
        assert!(all.contains("Path_10"), "{all}");
        let f = go(&mut app, "find text=table");
        assert!(f.message.contains("Table"), "{}", f.message);
        let d = go(&mut app, "describe name=Table");
        assert!(
            d.rows
                .iter()
                .any(|r| r.starts_with("frame Table.top at (1600.0, 0.0, 720.0)"))
        );
        let d = go(&mut app, "describe name=Path_10");
        assert!(d.rows.len() >= 4);
        let r = go(&mut app, "rapid.read");
        assert!(r.rows.iter().any(|l| l.contains("MODULE")), "{:?}", r.rows);
        let mut ctx = Ctx {
            app: &mut app,
            settings: None,
        };
        let e = run(&mut ctx, &Call::parse("describe name=Tabel").unwrap()).unwrap_err();
        assert_eq!(e.unknown.as_deref(), Some("Tabel"));
    }
}
