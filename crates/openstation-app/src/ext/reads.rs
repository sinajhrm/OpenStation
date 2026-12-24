//! What an extension reads of the station (`station.read`): plain JSON built
//! from the program's state, the same for a station and an opened backup.
//!
//! - `paths`: `[{name, moves, length_mm, wobj}]` (a backup's routines);
//! - `targets` (`path` optional): `[{name, wobj, pose}]`;
//! - `parts`: `[{name, kind, size_mm, pose, top_z}]`;
//! - `get` (`name`, also a face frame such as `Table.top`): `{name, kind, pose}`;
//! - `selection`: `{targets, paths, moves, parts}` (names);
//! - `overview`: the `overview` command's sentence and rows.
//!
//! A pose is `{xyz: [mm], quat: [w, x, y, z]}` in the world.

use crate::api::{self, Call, Ctx};
use crate::faces::{self, Side};
use crate::hook::AppAutomation;
use crate::imported::FrameRef;
use crate::state::AppState;
use serde_json::{Value, json};
use station_model::scene::{ObjectKind, Pose};

/// A pose as JSON.
#[must_use]
pub fn pose(p: Pose) -> Value {
    let q = p.rotation;
    json!({
        "xyz": [p.translation.x, p.translation.y, p.translation.z],
        "quat": [q.w, q.x, q.y, q.z],
    })
}

fn kind_word(k: ObjectKind) -> &'static str {
    match k {
        ObjectKind::Part => "part",
        ObjectKind::Fixture => "fixture",
        ObjectKind::Obstacle => "obstacle",
        ObjectKind::WorkObject => "wobj",
        ObjectKind::Tool => "tool",
        ObjectKind::Robot | ObjectKind::RobotLink => "robot",
    }
}

/// Read `what` (`params` holds `name` or `path` where it needs one).
///
/// # Errors
/// An unknown `what`, a missing or unknown name (a sentence).
pub fn read(app: &mut AppAutomation, what: &str, params: &Value) -> Result<Value, String> {
    let arg = |k: &str| params.get(k).and_then(Value::as_str).map(str::trim);
    match what {
        "paths" => Ok(paths(&app.state)),
        "targets" => targets(&app.state, arg("path").filter(|p| !p.is_empty())),
        "parts" => Ok(parts(&app.state)),
        "get" => get(
            &app.state,
            arg("name").ok_or("station.read get needs a name")?,
        ),
        "selection" => Ok(selection(&app.state)),
        "overview" => {
            let mut ctx = Ctx {
                app,
                settings: None,
            };
            let o = api::run(&mut ctx, &Call::new("overview")).map_err(|e| e.message)?;
            Ok(json!({"message": o.message, "rows": o.rows}))
        }
        other => Err(format!(
            "station.read has no {other:?}: it reads paths, targets, parts, get, selection, overview"
        )),
    }
}

fn paths(s: &AppState) -> Value {
    if let Some(cell) = &s.cell {
        return cell
            .build
            .routines
            .iter()
            .enumerate()
            .map(|(i, r)| {
                json!({
                    "name": r.name,
                    "moves": r.moves.len(),
                    "length_mm": crate::program_ops::cell_routine_length_mm(&cell.build, i),
                    "wobj": Value::Null,
                })
            })
            .collect();
    }
    s.program
        .paths
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let wobj = s
                .path_targets(i)
                .into_iter()
                .filter_map(|t| s.station.targets().iter().find(|x| x.id == t))
                .find_map(|t| t.frame.and_then(|f| s.station.object(f)))
                .map(|o| o.name.clone());
            json!({
                "name": p.name,
                "moves": p.rows.len(),
                "length_mm": crate::program_ops::station_path_length_mm(s, i),
                "wobj": wobj,
            })
        })
        .collect()
}

fn targets(s: &AppState, path: Option<&str>) -> Result<Value, String> {
    if let Some(cell) = &s.cell {
        let b = &cell.build;
        let list: Vec<usize> = match path {
            Some(p) => {
                let r = b
                    .routines
                    .iter()
                    .position(|r| r.name.eq_ignore_ascii_case(p))
                    .ok_or_else(|| format!("the backup has no routine {p}"))?;
                cell.routine_targets(r)
            }
            None => (0..b.targets.len()).collect(),
        };
        return Ok(list
            .into_iter()
            .filter_map(|i| b.targets.get(i))
            .map(|t| {
                let wobj = match &t.frame {
                    FrameRef::World => Value::Null,
                    FrameRef::Frame(f) => b.frames.get(*f).map_or(Value::Null, |f| json!(f.name)),
                    FrameRef::Unresolved(n) => json!(n),
                };
                json!({
                    "name": t.name,
                    "wobj": wobj,
                    "pose": t.world.map_or(Value::Null, pose),
                })
            })
            .collect());
    }
    let ids: Vec<_> = match path {
        Some(p) => {
            let i = s
                .program
                .paths
                .iter()
                .position(|x| x.name.eq_ignore_ascii_case(p))
                .ok_or_else(|| format!("the station has no path {p}"))?;
            s.path_targets(i)
        }
        None => s.station.targets().iter().map(|t| t.id).collect(),
    };
    Ok(ids
        .into_iter()
        .filter_map(|id| s.station.targets().iter().find(|t| t.id == id))
        .map(|t| {
            json!({
                "name": t.name,
                "wobj": t.frame.and_then(|f| s.station.object(f)).map(|o| o.name.clone()),
                "pose": s.station.target_world_pose(t.id).map_or(Value::Null, pose),
            })
        })
        .collect())
}

fn parts(s: &AppState) -> Value {
    s.station
        .objects()
        .iter()
        .filter(|o| {
            matches!(
                o.kind,
                ObjectKind::Part | ObjectKind::Fixture | ObjectKind::Obstacle
            )
        })
        .map(|o| {
            let bounds = faces::world_bounds(&s.station, o.id);
            json!({
                "name": o.name,
                "kind": kind_word(o.kind),
                "size_mm": bounds.map_or(Value::Null, |(lo, hi)| {
                    let d = hi - lo;
                    json!([d.x, d.y, d.z])
                }),
                "pose": s.station.world_pose(o.id).map_or(Value::Null, pose),
                "top_z": bounds.map_or(Value::Null, |(_, hi)| json!(hi.z)),
            })
        })
        .collect()
}

fn get(s: &AppState, name: &str) -> Result<Value, String> {
    // A face frame: `Part.top`.
    if let Some((part, side)) = name.rsplit_once('.')
        && let Some(side) = Side::from_word(side)
        && let Some(o) = s
            .station
            .objects()
            .iter()
            .find(|o| o.name.eq_ignore_ascii_case(part))
    {
        let p = faces::face_frame(&s.station, o.id, side)
            .ok_or_else(|| format!("{part} has no {} face", side.word()))?;
        return Ok(json!({"name": name, "kind": "face", "pose": pose(p)}));
    }
    if let Some(o) = s
        .station
        .objects()
        .iter()
        .find(|o| o.name.eq_ignore_ascii_case(name))
    {
        return Ok(json!({
            "name": o.name,
            "kind": kind_word(o.kind),
            "pose": s.station.world_pose(o.id).map_or(Value::Null, pose),
        }));
    }
    if let Some(cell) = &s.cell {
        let b = &cell.build;
        if let Some(t) = b.targets.iter().find(|t| t.name.eq_ignore_ascii_case(name)) {
            return Ok(json!({
                "name": t.name, "kind": "target",
                "pose": t.world.map_or(Value::Null, pose),
            }));
        }
        if let Some(f) = b.frames.iter().find(|f| f.name.eq_ignore_ascii_case(name)) {
            return Ok(json!({"name": f.name, "kind": "wobj", "pose": pose(f.world)}));
        }
    }
    if let Some(t) = s
        .station
        .targets()
        .iter()
        .find(|t| t.name.eq_ignore_ascii_case(name))
    {
        return Ok(json!({
            "name": t.name, "kind": "target",
            "pose": s.station.target_world_pose(t.id).map_or(Value::Null, pose),
        }));
    }
    Err(format!("nothing is named {name}"))
}

fn selection(s: &AppState) -> Value {
    let sel = &s.selection;
    let mut parts: Vec<String> = Vec::new();
    for o in sel.objects.iter().chain(s.selected.iter()) {
        if let Some(obj) = s.station.object(*o)
            && !parts.contains(&obj.name)
        {
            parts.push(obj.name.clone());
        }
    }
    let (targets, paths): (Vec<String>, Vec<String>) = match &s.cell {
        Some(cell) => (
            sel.cell_targets
                .iter()
                .filter_map(|t| cell.build.targets.get(*t).map(|x| x.name.clone()))
                .collect(),
            sel.cell_routines
                .iter()
                .filter_map(|r| cell.build.routines.get(*r).map(|x| x.name.clone()))
                .collect(),
        ),
        None => (
            sel.targets
                .iter()
                .filter_map(|t| s.station.targets().iter().find(|x| x.id == *t))
                .map(|t| t.name.clone())
                .collect(),
            sel.paths
                .iter()
                .filter_map(|p| s.program.paths.get(*p).map(|x| x.name.clone()))
                .collect(),
        ),
    };
    json!({"targets": targets, "paths": paths, "moves": [], "parts": parts})
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn reads_of_the_demo_station_and_a_backup() {
        let mut app = AppAutomation::new(AppState::demo());
        let parts = read(&mut app, "parts", &json!({})).unwrap();
        let first = &parts.as_array().unwrap()[0];
        assert!(
            first["name"].is_string() && first["size_mm"].is_array(),
            "{parts}"
        );
        let paths = read(&mut app, "paths", &json!({})).unwrap();
        assert!(!paths.as_array().unwrap().is_empty(), "{paths}");
        let name = paths[0]["name"].as_str().unwrap().to_owned();
        let t = read(&mut app, "targets", &json!({"path": name})).unwrap();
        assert!(
            t.as_array()
                .unwrap()
                .iter()
                .all(|t| t["pose"]["xyz"].is_array()),
            "{t}"
        );
        let part = first["name"].as_str().unwrap();
        let top = read(&mut app, "get", &json!({"name": format!("{part}.top")})).unwrap();
        assert_eq!(top["kind"], "face");
        assert!(read(&mut app, "get", &json!({"name": "Nothing here"})).is_err());
        assert!(
            read(&mut app, "colours", &json!({}))
                .unwrap_err()
                .contains("paths, targets")
        );
        let o = read(&mut app, "overview", &json!({})).unwrap();
        assert!(o["rows"].as_array().is_some_and(|r| !r.is_empty()));
        assert_eq!(
            read(&mut app, "selection", &json!({})).unwrap()["moves"],
            json!([])
        );
        // With a backup open: its routines and targets.
        let dir = std::env::temp_dir().join(format!(
            "openstation-extreads-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let backup = dir.join("Cell");
        crate::imported::write_sample_backup(&backup).unwrap();
        let mut ctx = Ctx {
            app: &mut app,
            settings: None,
        };
        api::run(&mut ctx, &Call::new("open").with("path", backup.display())).unwrap();
        let routines = read(&mut app, "paths", &json!({})).unwrap();
        let n = app.state.cell.as_ref().unwrap().build.routines.len();
        assert_eq!(routines.as_array().unwrap().len(), n);
        let all = read(&mut app, "targets", &json!({})).unwrap();
        assert_eq!(
            all.as_array().unwrap().len(),
            app.state.cell.as_ref().unwrap().build.targets.len()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
