//! `import` and `import.check`: a part file into the station, and what a
//! file holds before it is imported. A STEP assembly becomes one station
//! part per placed part (`as=parts`, the default) or one part of
//! everything (`as=one`). The window's File ▸ Import, drag and drop and
//! `--open` end in the same [`AppState::add_read_part`].

use super::{ApiError, Args, Ctx, Outcome};
use crate::i18n::{Text, fill, tr};
use crate::state::{ImportAs, ImportedPart};
use std::path::Path;

/// The words of `import as=`.
pub(super) const IMPORT_AS: &[&str] = &["parts", "one"];

/// The sentence of a file that could not be read: the window's, naming the
/// file, then what is wrong with it.
fn read_failed(path: &Path, e: &station_model::import::ImportError) -> ApiError {
    ApiError::new(fill(
        tr(Text::StatusImportFailed),
        &[&path.display().to_string(), &e.to_string()],
    ))
}

/// `import path= [as=parts|one]`.
pub(super) fn import(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    // The value is checked before the file is read.
    let how = match a.choice("as", IMPORT_AS)?.as_deref() {
        Some("one") => ImportAs::One,
        _ => ImportAs::Parts,
    };
    import_path_as(ctx, Path::new(a.need("path")?), how)
}

/// Import a part file as `import` does by default (`recent.open` on a
/// part file); the file goes on top of Open recent.
pub(super) fn import_path(ctx: &mut Ctx<'_>, path: &Path) -> Result<Outcome, ApiError> {
    import_path_as(ctx, path, ImportAs::Parts)
}

fn import_path_as(ctx: &mut Ctx<'_>, path: &Path, how: ImportAs) -> Result<Outcome, ApiError> {
    let part = ctx
        .app
        .state
        .import_path_as(path, how)
        .map_err(|e| read_failed(path, &e))?;
    let mut message = imported_message(&part);
    // As File ▸ Import does: the part file goes on top of Open recent.
    super::remember_recent(&mut ctx.app.recent, path, &mut message);
    Ok(Outcome {
        message,
        rows: part.notes.iter().map(|n| format!("note: {n}")).collect(),
        reloaded: false,
    })
}

/// What an import added, in one sentence.
fn imported_message(part: &ImportedPart) -> String {
    if part.ids.len() > 1 {
        format!(
            "imported {}: {} parts ({} shapes), {} triangles, {} exact circles",
            part.name,
            part.ids.len(),
            part.shapes,
            part.triangles,
            part.circles
        )
    } else {
        format!(
            "imported {} ({} triangles, {} exact circles)",
            part.name, part.triangles, part.circles
        )
    }
}

/// `import.check path=`: read the file as `import` would and say what it
/// holds, without changing anything: the faces read, the faces left out
/// grouped by reason, the notes, and each placed part of an assembly with
/// its assemblies, position and turn.
pub(super) fn check(_ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let path = Path::new(a.need("path")?);
    let imported = crate::state::read_part(path).map_err(|e| read_failed(path, &e))?;
    let file = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into(),
    );
    let skipped = &imported.skipped_faces;
    let mut rows = vec![
        format!("faces read: {}", imported.faces),
        format!("faces skipped: {}", skipped.len()),
    ];
    // Each reason once, with how many faces it left out, in the order met.
    let mut reasons: Vec<(&str, usize)> = Vec::new();
    for s in skipped {
        let why = s.split_once(": ").map_or(s.as_str(), |(_, why)| why);
        match reasons.iter_mut().find(|(r, _)| *r == why) {
            Some((_, n)) => *n += 1,
            None => reasons.push((why, 1)),
        }
    }
    rows.extend(reasons.iter().map(|(why, n)| format!("  {n} x {why}")));
    // The notes begin with the skipped faces, listed above by reason.
    rows.extend(
        imported
            .notes
            .iter()
            .skip(skipped.len())
            .map(|n| format!("note: {n}")),
    );
    let triangles = imported.mesh.triangle_count();
    let message = match &imported.assembly {
        Some(asm) => {
            for i in &asm.instances {
                let (z, y, x) = i.pose.rotation.to_euler(glam::EulerRot::ZYX);
                let within = if i.path.is_empty() {
                    String::new()
                } else {
                    format!(" (in {})", i.path.join(" > "))
                };
                rows.push(format!(
                    "part {}{within}: at {} mm, r [{}, {}, {}] deg (about X, Y, Z)",
                    i.name,
                    super::commands::show(i.pose.translation),
                    deg(x),
                    deg(y),
                    deg(z)
                ));
            }
            format!(
                "{file}: {} parts ({} shapes), {} faces read, {} skipped, {triangles} triangles",
                asm.instances.len(),
                asm.shapes.len(),
                imported.faces,
                skipped.len()
            )
        }
        None => format!(
            "{file}: one part, {} faces read, {} skipped, {triangles} triangles",
            imported.faces,
            skipped.len()
        ),
    };
    Ok(Outcome {
        message,
        rows,
        reloaded: false,
    })
}

/// Radians as degrees with three decimals, never `-0.000`.
fn deg(rad: f64) -> String {
    let s = format!("{:.3}", rad.to_degrees());
    if s.trim_start_matches('-')
        .chars()
        .all(|c| c == '0' || c == '.')
    {
        s.trim_start_matches('-').to_owned()
    } else {
        s
    }
}
