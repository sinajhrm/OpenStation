//! Regression evidence from real CAD exporters: two public NIST test
//! parts (docs/plan/m2-step.md, package M2-c7).
//!
//! The files come from NIST's "MBE PMI validation and conformance
//! testing" STEP archive, which NIST says "can be used without any
//! restrictions" (Fact 28 of the brief). Until the project decides that
//! they may sit in the repository, they are fetched by hand into the
//! git-ignored `e2e/external/` folder (its README says how). When they are
//! absent the test says so on its output and returns: a passing line in
//! the summary then proves nothing, and the progress log must not quote it
//! as a run.
//!
//! What is asserted per file: every face read (none skipped), no face with
//! a degenerate boundary, the face count and length unit the file states,
//! each torus face within a few thousand triangles and within the chord
//! tolerance of its torus at every triangle's and edge's middle, and each
//! `CLOSED_SHELL` read on its own is watertight with a positive (outward)
//! volume.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::tests::{assert_watertight, farthest_off, signed_volume};
use super::*;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// One public file and what its own text states.
struct NistFile {
    /// File name inside `e2e/external/`.
    name: &'static str,
    /// Size of the file as published in the archive, bytes: another
    /// revision (or a copy with changed line ends) is refused, not read.
    bytes: u64,
    /// `ADVANCED_FACE` instances in the file (a text count).
    faces: usize,
    /// `CLOSED_SHELL` instances in the file.
    closed_shells: usize,
    /// Millimetres per length unit the file declares.
    mm_per_unit: f64,
}

/// The two files (sizes and counts read from the files of the archive
/// `https://www.nist.gov/document/nist-pmi-step-files`, folder
/// "AP203 geometry only", fetched 2026-12-23).
const FILES: [NistFile; 2] = [
    // Analytic: planes, cylinders, two ring tori; two millimetre contexts
    // joined by a plain SHAPE_REPRESENTATION_RELATIONSHIP.
    NistFile {
        name: "nist_ftc_11_asme1_rb.stp",
        bytes: 7_634,
        faces: 6,
        closed_shells: 1,
        mm_per_unit: 1.0,
    },
    // Inch units; rational B-spline surfaces as complex instances,
    // B-spline edge curves, tori, cones, spheres. 208 faces in its closed
    // shell and one in an open shell.
    NistFile {
        name: "nist_ctc_05_asme1_rd.stp",
        bytes: 326_817,
        faces: 209,
        closed_shells: 1,
        mm_per_unit: 25.4,
    },
];

fn external_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../e2e/external")
}

/// The file's units and boundary tolerance, as [`read_shape`] takes them.
fn file_units(ex: &Exchange) -> ShapeUnits {
    let mut notes = Vec::new();
    let (mm, rad) = units(ex, &mut notes);
    ShapeUnits {
        mm,
        rad,
        tol: boundary_tolerance(ex, mm),
    }
}

/// The faces among `faces` whose triangulation had to force triangles
/// through a degenerate boundary, each with its count of forced
/// triangles: [`FaceMesh::forced`] read directly, with one reader for all
/// of them as [`read_shape`] uses one, not the wording of the note that
/// [`assemble`] writes about them.
fn forced_faces(ex: &Exchange, faces: &[u64], u: ShapeUnits) -> Vec<(u64, usize)> {
    let mut reader = Reader {
        ex,
        mm: u.mm,
        rad: u.rad,
        tol: u.tol,
        edges: HashMap::new(),
        circles: BTreeMap::new(),
        round_spline_edges: 0,
    };
    faces
        .iter()
        .filter_map(|&f| match reader.face(f) {
            Ok(fm) if fm.forced > 0 => Some((f, fm.forced)),
            _ => None,
        })
        .collect()
}

/// Most triangles a torus face of these parts may have. Before the
/// refinement stopped at the tolerance (docs/decisions.md, package M2-c8)
/// one fillet of ftc_11 had 65 842 and the largest torus faces of ctc_05
/// 12 604; "a few thousand" was the target set for the fix.
const MOST_TORUS_TRIANGLES: usize = 4000;

/// Each torus face among `faces` (read with one reader for all of them):
/// its id, triangles and the farthest any triangle's or edge's middle
/// lies from the exact torus, millimetres.
fn torus_faces(ex: &Exchange, faces: &[u64], u: ShapeUnits) -> Vec<(u64, usize, f64)> {
    let mut reader = Reader {
        ex,
        mm: u.mm,
        rad: u.rad,
        tol: u.tol,
        edges: HashMap::new(),
        circles: BTreeMap::new(),
        round_spline_edges: 0,
    };
    let mut out = Vec::new();
    for &f in faces {
        let r = ex.record(f).unwrap().clone();
        let surface = reader.surface(reference(&r, 2).unwrap()).map(|s| s.0);
        let fm = reader.face(f).unwrap();
        if let Ok(Surface::Torus(frame, big, small)) = surface {
            let worst = farthest_off(&fm, |p| {
                let l = frame.local(p);
                ((l.x.hypot(l.y) - big).hypot(l.z) - small).abs()
            });
            out.push((f, fm.triangles.len(), worst));
        }
    }
    out
}

/// One closed shell read as a part of its own.
struct Shell {
    /// Its `CLOSED_SHELL` instance.
    id: u64,
    /// Its distinct faces.
    faces: Vec<u64>,
    /// The part read from them.
    part: CadPart,
}

/// Each closed shell of the file read as a part of its own, with the
/// file's units and tolerance.
fn closed_shells(ex: &Exchange, u: ShapeUnits) -> Vec<Shell> {
    let mut out = Vec::new();
    for id in ex.ids_of("CLOSED_SHELL") {
        let shell = ex.record(id).unwrap();
        let mut faces: Vec<u64> = list(shell, 1).iter().filter_map(Param::as_ref_id).collect();
        faces.sort_unstable();
        faces.dedup();
        let part = read_shape(ex, &faces, u, Vec::new())
            .unwrap_or_else(|e| panic!("closed shell #{id}: {e:?}"));
        out.push(Shell { id, faces, part });
    }
    out
}

/// One file checked; the line it adds to the printed summary.
fn check(file: &NistFile, path: &Path) -> String {
    let data = std::fs::read(path).unwrap();
    assert_eq!(
        data.len() as u64,
        file.bytes,
        "{} is {} bytes, not the {} bytes of the published file this check expects; \
         fetch it again as e2e/external/README.md says",
        file.name,
        data.len(),
        file.bytes
    );
    let text = String::from_utf8(data).unwrap();

    let started = Instant::now();
    let part = read(&text).unwrap_or_else(|e| panic!("{}: {e}", file.name));
    let took = started.elapsed();

    assert!(
        part.skipped.is_empty(),
        "{}: {} face(s) skipped: {:?}",
        file.name,
        part.skipped.len(),
        part.skipped
    );
    assert_eq!(part.faces, file.faces, "{}: faces read", file.name);
    assert_eq!(part.mm_per_unit, file.mm_per_unit, "{}: unit", file.name);

    // Every face of every shell, the open one included: none forced.
    let ex = part21::parse(&text).unwrap();
    let u = file_units(&ex);
    let every = shell_faces(&ex);
    assert_eq!(every.len(), file.faces, "{}: faces in shells", file.name);
    let forced = forced_faces(&ex, &every, u);
    assert!(
        forced.is_empty(),
        "{}: faces with forced triangles (face, count): {forced:?}",
        file.name
    );

    // Round faces refined to the tolerance, not beyond.
    let tori = torus_faces(&ex, &every, u);
    for &(f, n, worst) in &tori {
        assert!(
            n <= MOST_TORUS_TRIANGLES,
            "{}: torus face #{f} has {n} triangles, more than {MOST_TORUS_TRIANGLES}",
            file.name
        );
        assert!(
            worst <= CHORD_TOL_MM * (1.0 + 1e-9),
            "{}: torus face #{f}: a triangle or edge middle {worst} mm off the torus",
            file.name
        );
    }
    let tori_text: Vec<String> = tori
        .iter()
        .map(|(f, n, worst)| format!("#{f} {n} ({worst:.4} mm)"))
        .collect();

    let shells = closed_shells(&ex, u);
    assert_eq!(
        shells.len(),
        file.closed_shells,
        "{}: closed shells",
        file.name
    );
    let mut shell_text = Vec::new();
    for Shell {
        id,
        faces,
        part: shell,
    } in &shells
    {
        let what = format!("{} closed shell #{id}", file.name);
        assert!(shell.skipped.is_empty(), "{what}: {:?}", shell.skipped);
        let forced = forced_faces(&ex, faces, u);
        assert!(
            forced.is_empty(),
            "{what}: faces with forced triangles (face, count): {forced:?}"
        );
        assert_eq!(shell.faces, faces.len(), "{what}: faces read");
        assert_watertight(&shell.mesh, &what);
        let volume = signed_volume(&shell.mesh);
        assert!(volume > 0.0, "{what}: volume {volume} mm3 is not positive");
        shell_text.push(format!(
            "closed shell #{id} {} faces watertight, volume {volume:.0} mm3",
            faces.len()
        ));
    }

    format!(
        "{}: {} faces, 0 skipped, {} triangles, {} circles, {} mm per unit, {}; read in {} ms; \
         notes: {:?}; torus faces (triangles, farthest off): {}",
        file.name,
        part.faces,
        part.mesh.triangle_count(),
        part.circles.len(),
        part.mm_per_unit,
        shell_text.join(", "),
        took.as_millis(),
        part.notes,
        tori_text.join(", ")
    )
}

/// Every file of [`FILES`] that is in `dir` checked: the summary line of
/// each, and the names of those that are not there.
fn run(dir: &Path) -> (Vec<String>, Vec<&'static str>) {
    let mut ran = Vec::new();
    let mut absent = Vec::new();
    for file in &FILES {
        let path = dir.join(file.name);
        if path.is_file() {
            ran.push(check(file, &path));
        } else {
            absent.push(file.name);
        }
    }
    (ran, absent)
}

#[test]
fn nist_check_without_the_files_checks_nothing_and_names_them() {
    let (ran, absent) = run(&external_dir().join("no-such-folder"));
    assert!(ran.is_empty());
    assert_eq!(absent, FILES.map(|f| f.name));
}

#[test]
#[allow(clippy::print_stderr)] // whether it ran, and the counts, for the progress log
fn nist_parts_import_without_skips() {
    let (ran, absent) = run(&external_dir());
    if ran.is_empty() {
        // No `#[ignore]`: the check runs wherever the files are present.
        eprintln!(
            "NIST check did not run: none of {} is in e2e/external/ (see e2e/external/README.md)",
            absent.join(", ")
        );
        return;
    }
    eprintln!("NIST check ran on {} of {} files", ran.len(), FILES.len());
    for line in &ran {
        eprintln!("  {line}");
    }
    if !absent.is_empty() {
        eprintln!("  not present, not checked: {}", absent.join(", "));
    }
}
