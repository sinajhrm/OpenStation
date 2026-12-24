//! Malformed-input tests for station-model's readers (REL-a3a): STEP (and
//! its Part 21 parser on its own), SAT, STL, OBJ and glTF.
//!
//! Every entry point is run on the empty input, on truncations of valid
//! seeds, on seeded byte and line mutations, on hostile numbers (counts and
//! lengths `0`, `u32::MAX`, negative, NaN, `1e400`) and on nesting far
//! deeper than any real file. The oracle: no panic, done within 2 s in a
//! debug build (fuzzkit's guard), and every error names its format - and,
//! for OpenStation's own Part 21 parser, the line.
//!
//! Sizes are small on purpose (at most 16 truncations and 32 mutations per
//! seed); `examples/import_fuzz.rs` makes the long runs. A failing input is
//! saved under the test's temporary folder and named in the failure.
//! Inputs that once broke a reader live in `tests/corpus/malformed/` and are
//! replayed by `corpus_inputs_stay_fixed`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod malformed_inputs;

use std::path::{Path, PathBuf};
use std::time::Duration;

use fuzzkit::bytes::{self, HOSTILE_F32, HOSTILE_NUMBERS, HOSTILE_U32};
use fuzzkit::guard::{Outcome, run_guarded};
use fuzzkit::rng::SplitMix64;
use malformed_inputs::{Target, check_part21_message, glb_length_fields};

/// The time one input may take in a debug build.
const LIMIT: Duration = Duration::from_secs(2);
/// Truncations per seed.
const TRUNCATIONS: usize = 16;
/// Mutated inputs per seed.
const MUTATIONS: usize = 32;
/// Inputs with hostile numbers per seed.
const HOSTILE: usize = 32;

/// Run `target` on `input` under the guard; `Err` says what went wrong.
fn guarded(target: Target, input: &[u8]) -> Result<(), String> {
    let owned = input.to_vec();
    match run_guarded(move || target.run(&owned), LIMIT) {
        Outcome::Done(Ok(())) => Ok(()),
        Outcome::Done(Err(why)) => Err(why),
        Outcome::Panicked(message) => Err(format!("panicked: {message}")),
        Outcome::TimedOut => Err(format!("took longer than {} s", LIMIT.as_secs())),
        Outcome::NotStarted(why) => Err(why),
    }
}

/// Fail the test, naming the input and where it was saved, when `target`
/// mishandles `input`.
fn expect_robust(target: Target, what: &str, input: &[u8]) {
    if let Err(why) = guarded(target, input) {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("malformed")
            .join(target.name());
        let saved = fuzzkit::crash::save_as(&folder, &why, input, what, target.extension())
            .map_or_else(|e| format!("(not saved: {e})"), |p| p.display().to_string());
        panic!(
            "{} on {what} ({} bytes): {why}\ninput saved at {saved}",
            target.name(),
            input.len()
        );
    }
}

fn truncations(target: Target) {
    for (name, seed) in target.seeds() {
        // The seed itself is valid and must be read.
        expect_robust(target, &format!("seed {name}"), &seed);
        for cut in bytes::truncations(&seed, TRUNCATIONS) {
            expect_robust(
                target,
                &format!("seed {name} cut to {} bytes", cut.len()),
                cut,
            );
        }
    }
}

fn mutations(target: Target) {
    let mut rng = SplitMix64::new(0x0A3A_0000 + u64::from(target.tag()));
    for (name, seed) in target.seeds() {
        let max_len = seed.len() * 2 + 64;
        for k in 0..MUTATIONS {
            let mut input = seed.clone();
            let mut applied = Vec::new();
            for _ in 0..1 + rng.index(4) {
                if let Some(m) = bytes::mutate(&mut rng, &mut input, target.dictionary(), max_len) {
                    applied.push(m.name());
                }
            }
            expect_robust(
                target,
                &format!("seed {name} mutation {k} ({})", applied.join(", ")),
                &input,
            );
        }
    }
}

fn hostile_numbers(target: Target) {
    let mut rng = SplitMix64::new(0x0A3A_1000 + u64::from(target.tag()));
    for (name, seed) in target.seeds() {
        let max_len = seed.len() * 2 + 64;
        for k in 0..HOSTILE {
            let mut input = seed.clone();
            let swaps = 1 + rng.index(3);
            for _ in 0..swaps {
                bytes::replace_number(&mut rng, &mut input, HOSTILE_NUMBERS, max_len);
            }
            expect_robust(
                target,
                &format!("seed {name} with {swaps} hostile numbers, case {k}"),
                &input,
            );
        }
    }
}

/// A Part 21 file whose DATA section holds `data`.
fn step_with_data(data: &str) -> String {
    format!(
        "ISO-10303-21;\nHEADER;\nFILE_SCHEMA(('AUTOMOTIVE_DESIGN'));\nENDSEC;\nDATA;\n{data}\nENDSEC;\nEND-ISO-10303-21;\n"
    )
}

// ---- STEP (the whole importer) ----------------------------------------------

#[test]
fn step_never_panics_on_truncations() {
    truncations(Target::Step);
}

#[test]
fn step_never_panics_on_mutations() {
    mutations(Target::Step);
}

#[test]
fn step_hostile_counts_are_handled() {
    hostile_numbers(Target::Step);
    let deep = bytes::deep_nesting("(", "0.", ")", 10_000);
    for data in [
        format!("#1=CARTESIAN_POINT('',{deep});"),
        "#99999999999999999999=CARTESIAN_POINT('',(0.,0.,0.));".to_owned(),
        "#1=CARTESIAN_POINT('',(1.E400,0.,0.));".to_owned(),
        // A shell whose face list names itself, and a loop of references.
        "#1=CLOSED_SHELL('',(#1));#2=MANIFOLD_SOLID_BREP('',#1);".to_owned(),
        "#1=EDGE_LOOP('',(#2));#2=ORIENTED_EDGE('',*,*,#1,.T.);#3=FACE_OUTER_BOUND('',#1,.T.);\
         #4=ADVANCED_FACE('',(#3),#5,.T.);#5=PLANE('',#6);#6=AXIS2_PLACEMENT_3D('',#7,$,$);\
         #7=CARTESIAN_POINT('',(0.,0.,0.));#8=CLOSED_SHELL('',(#4));"
            .to_owned(),
        // A B-spline whose degree and knot multiplicities are absurd.
        "#1=B_SPLINE_CURVE_WITH_KNOTS('',4294967295,(#2,#2),.UNSPECIFIED.,.F.,.F.,\
         (4294967295,4294967295),(0.,1.),.UNSPECIFIED.);#2=CARTESIAN_POINT('',(0.,0.,0.));"
            .to_owned(),
    ] {
        expect_robust(
            Target::Step,
            "a hand-made hostile file",
            step_with_data(&data).as_bytes(),
        );
    }
}

#[test]
fn step_errors_say_where() {
    // A broken token on line 7: the import error names STEP and line 7.
    let text = "ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\n#1=CARTESIAN_POINT('',(0.,0.,0.));\n\
                #2=DIRECTION('',(0.,0.,1.));\n#3=LINE('',#1,?);\nENDSEC;\nEND-ISO-10303-21;\n";
    let err = station_model::import::import_bytes(
        station_model::import::Format::Step,
        text.as_bytes(),
        None,
        station_model::import::ImportOptions::defaults_for(station_model::import::Format::Step),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("Step") || err.contains("STEP"), "{err}");
    assert!(err.contains("line 7"), "{err}");
    // Every truncation that fails to parse says where (the oracle checks
    // the line of each); at least one of them must be such a failure.
    let seed = &Target::Step.seeds()[0].1;
    let mut parse_errors = 0;
    for cut in bytes::truncations(seed, TRUNCATIONS) {
        expect_robust(Target::Step, "a truncation", cut);
        let format = station_model::import::Format::Step;
        if let Err(e) = station_model::import::import_bytes(
            format,
            cut,
            None,
            station_model::import::ImportOptions::defaults_for(format),
        ) && e.to_string().contains("line ")
        {
            parse_errors += 1;
        }
    }
    assert!(
        parse_errors > 0,
        "no truncation gave a parse error with its line"
    );
}

// ---- Part 21 (the parser alone) ---------------------------------------------

#[test]
fn part21_never_panics_on_truncations() {
    truncations(Target::Part21);
}

#[test]
fn part21_never_panics_on_mutations() {
    mutations(Target::Part21);
}

#[test]
fn part21_hostile_counts_are_handled() {
    hostile_numbers(Target::Part21);
    let deep_list = bytes::deep_nesting("(", "1.", ")", 10_000);
    let deep_typed = bytes::deep_nesting("A(", "1.", ")", 10_000);
    for data in [
        format!("#1=X({deep_list});"),
        format!("#1=X({deep_typed});"),
        format!("#1=({});", "A()".repeat(10_000)),
        "#18446744073709551616=X();".to_owned(),
        "#1=X(1.E400);".to_owned(),
        "#1=X('never closed);".to_owned(),
        "#1=X(/* never closed".to_owned(),
    ] {
        expect_robust(
            Target::Part21,
            "a hand-made hostile file",
            step_with_data(&data).as_bytes(),
        );
    }
    // Ten thousand nested lists are refused, with the line.
    let text = step_with_data(&format!("#1=X({deep_list});"));
    let err = station_model::step::part21::parse(&text)
        .unwrap_err()
        .to_string();
    assert!(err.contains("nested too deeply"), "{err}");
    check_part21_message(&err).unwrap();
}

#[test]
fn part21_errors_say_where() {
    let text = step_with_data("#1=X(1.,2.);\n#2=Y(#1,\n#1 #1);");
    let err = station_model::step::part21::parse(&text)
        .unwrap_err()
        .to_string();
    // The DATA section starts on line 6; the stray reference is on line 8.
    assert!(err.starts_with("line 8:"), "{err}");
    for (name, seed) in Target::Part21.seeds() {
        for cut in bytes::truncations(&seed, TRUNCATIONS) {
            let text = String::from_utf8_lossy(cut);
            if let Err(e) = station_model::step::part21::parse(&text) {
                check_part21_message(&e.to_string())
                    .unwrap_or_else(|why| panic!("seed {name}, {} bytes: {why}", cut.len()));
            }
        }
    }
}

// ---- SAT ------------------------------------------------------------------------

#[test]
fn sat_never_panics_on_truncations() {
    truncations(Target::Sat);
}

#[test]
fn sat_never_panics_on_mutations() {
    mutations(Target::Sat);
}

#[test]
fn sat_hostile_counts_are_handled() {
    hostile_numbers(Target::Sat);
    let header = "700 0 1 0\n@7 unknown 14 ACIS 7.0 NT 24 Mon Jan 01 00:00:00 2026\n1 9.9999999999999995e-07 1e-10\n";
    for body in [
        "body $-1 -1 $-1 $1 $-1 $-1 #\n@4294967295 x",
        "-999999999999999 body $-1 -1 $-1 $1 $-1 $-1 #\n",
        "-0 body $-1 -1 $-1 $0 $-1 $-1 #\n-0 lump $-1 -1 $-1 $-1 $0 $0 #\n",
        "body $-1 -1 $-1 $9223372036854775807 $-1 $-1 #\n",
        "body $-1 -1 $-1 $-9223372036854775808 $-1 $-1 #\n",
        // A lump, shell and face that point back at themselves.
        "body $-1 -1 $-1 $1 $-1 $-1 #\nlump $-1 -1 $-1 $1 $2 $0 #\nshell $-1 -1 $-1 $2 $-1 $3 $1 #\n\
         face $-1 -1 $-1 $3 $-1 $2 $-1 $-1 forward single #\n",
    ] {
        let text = format!("{header}{body}");
        expect_robust(Target::Sat, "a hand-made hostile file", text.as_bytes());
    }
    for first in [
        "700 4294967295 4294967295 0",
        "4294967296 0 1 0",
        "-700 0 1 0",
        "700 0 1 0 1e400",
    ] {
        let text = format!("{first}\nx\n1 1e400 nan\nEnd-of-ACIS-data\n");
        expect_robust(Target::Sat, "a hostile header", text.as_bytes());
    }
}

#[test]
fn sat_errors_say_where() {
    let header = "700 0 1 0\nx\n1 1e-06 1e-10\n";
    let err = station_model::sat::read(format!("{header}body $-1 @99 short #").as_bytes())
        .unwrap_err()
        .to_string();
    assert!(err.contains("SAT"), "{err}");
    // The counted string starts at byte 35 of the file.
    assert!(err.contains("byte 35"), "{err}");
    let err = station_model::sat::read(format!("{header}body $-1 @x #").as_bytes())
        .unwrap_err()
        .to_string();
    assert!(err.contains("byte 35"), "{err}");
    // Header problems name the header line.
    let err = station_model::sat::read(b"700 0 1 0\nx\n")
        .unwrap_err()
        .to_string();
    assert!(err.contains("SAT") && err.contains("header"), "{err}");
    let err = station_model::sat::read(b"seven 0 1 0\nx\n1 1 1\n")
        .unwrap_err()
        .to_string();
    assert!(err.contains("SAT") && err.contains("first line"), "{err}");
    // The importer wraps every one of them in a message that names SAT.
    for (name, seed) in Target::Sat.seeds() {
        for cut in bytes::truncations(&seed, TRUNCATIONS) {
            Target::Sat
                .run(cut)
                .unwrap_or_else(|why| panic!("seed {name}, {} bytes: {why}", cut.len()));
        }
    }
}

// ---- STL ------------------------------------------------------------------------

#[test]
fn stl_never_panics_on_truncations() {
    truncations(Target::Stl);
}

#[test]
fn stl_never_panics_on_mutations() {
    mutations(Target::Stl);
}

#[test]
fn stl_hostile_counts_are_handled() {
    hostile_numbers(Target::Stl);
    let binary = Target::Stl.seeds()[0].1.clone();
    // The triangle count after the 80-byte header.
    for &count in HOSTILE_U32 {
        let mut input = binary.clone();
        input.splice(80..84, count.to_le_bytes());
        expect_robust(Target::Stl, &format!("triangle count {count}"), &input);
    }
    // Every coordinate of the first triangle (after its normal) hostile.
    for &value in HOSTILE_F32 {
        let mut input = binary.clone();
        for k in 0..9 {
            let at = 84 + 12 + 4 * k;
            input.splice(at..at + 4, value.to_le_bytes());
        }
        expect_robust(Target::Stl, &format!("coordinates {value}"), &input);
    }
    // A header alone that claims u32::MAX triangles.
    let mut header_only = vec![0_u8; 80];
    header_only.extend(u32::MAX.to_le_bytes());
    expect_robust(
        Target::Stl,
        "a header claiming u32::MAX triangles",
        &header_only,
    );
}

#[test]
fn stl_errors_say_where() {
    // The stl_io crate's messages are its own; the importer names the
    // format around every one of them.
    for input in [&b""[..], b"solid x\nfacet normal 0 0 1\n", b"\0\0\0"] {
        Target::Stl.run(input).unwrap();
        let err = station_model::import::import_bytes(
            station_model::import::Format::Stl,
            input,
            None,
            station_model::import::ImportOptions::defaults_for(station_model::import::Format::Stl),
        );
        if let Err(e) = err {
            assert!(e.to_string().to_ascii_lowercase().contains("stl"), "{e}");
        }
    }
}

// ---- OBJ ------------------------------------------------------------------------

#[test]
fn obj_never_panics_on_truncations() {
    truncations(Target::Obj);
}

#[test]
fn obj_never_panics_on_mutations() {
    mutations(Target::Obj);
}

#[test]
fn obj_hostile_counts_are_handled() {
    hostile_numbers(Target::Obj);
    for text in [
        "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 4294967295\n",
        "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 -4294967295\n",
        "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 0\n",
        "v 0 0 0\nv 1 0 0\nv 0 1 0\nf -9223372036854775808 2 3\n",
        "v nan inf -inf\nv 1e400 0 0\nv 0 1 0\nf 1 2 3\n",
        "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1/4294967295/4294967295 2 3\n",
    ] {
        expect_robust(Target::Obj, "a hand-made hostile file", text.as_bytes());
    }
}

#[test]
fn obj_errors_say_where() {
    for input in [
        &b"v 0 0 0\nf 1 2 3\n"[..],
        b"v x y z\nf 1 1 1\n",
        b"\xFF\xFE",
    ] {
        let result = station_model::import::import_bytes(
            station_model::import::Format::Obj,
            input,
            None,
            station_model::import::ImportOptions::defaults_for(station_model::import::Format::Obj),
        );
        if let Err(e) = result {
            malformed_inputs::check_import_error(Target::Obj, &e).unwrap();
        }
    }
}

// ---- glTF -------------------------------------------------------------------------

#[test]
fn gltf_never_panics_on_truncations() {
    truncations(Target::Gltf);
}

#[test]
fn gltf_never_panics_on_mutations() {
    mutations(Target::Gltf);
}

#[test]
fn gltf_hostile_counts_are_handled() {
    hostile_numbers(Target::Gltf);
    // The binary container's three length fields.
    let glb = malformed_inputs::glb_triangle();
    for at in glb_length_fields(&glb) {
        for &value in HOSTILE_U32 {
            let mut input = glb.clone();
            input.splice(at..at + 4, value.to_le_bytes());
            expect_robust(
                Target::Gltf,
                &format!("GLB length at byte {at} = {value}"),
                &input,
            );
        }
    }
    // Counts, lengths and offsets in the JSON.
    let json = malformed_inputs::gltf_triangle();
    for (from, to) in [
        ("\"count\": 3", "\"count\": 4294967295"),
        ("\"count\": 3", "\"count\": 0"),
        ("\"count\": 3", "\"count\": -1"),
        (
            "\"byteLength\": 36, \"uri\"",
            "\"byteLength\": 4294967295, \"uri\"",
        ),
        ("\"byteLength\": 36}", "\"byteLength\": 0}"),
        (
            "\"byteLength\": 36}",
            "\"byteLength\": 36, \"byteOffset\": 4294967295}",
        ),
        (
            "\"byteLength\": 36}",
            "\"byteLength\": 36, \"byteStride\": 4}",
        ),
        ("\"mesh\": 0", "\"mesh\": 4294967295"),
        ("\"nodes\": [0]", "\"nodes\": [0, 0, 0]"),
        ("\"count\": 3", "\"count\": 18446744073709551615"),
        ("\"count\": 3", "\"count\": 10000000000000000000"),
        (
            "\"byteLength\": 36}",
            "\"byteLength\": 36, \"byteOffset\": 18446744073709551615}",
        ),
        (
            "\"bufferView\": 0,",
            "\"bufferView\": 0, \"byteOffset\": 18446744073709551615,",
        ),
        ("\"type\": \"VEC3\"", "\"type\": \"SCALAR\""),
        ("\"componentType\": 5126", "\"componentType\": 5121"),
        (
            "\"uri\": \"data:application/octet-stream;base64,",
            "\"uri\": \"%FF%FE.bin\", \"x\": \"",
        ),
        (
            "\"bufferView\": 0,",
            "\"sparse\": {\"count\": 0, \"indices\": {\"bufferView\": 0, \"componentType\": 5125}, \
             \"values\": {\"bufferView\": 0}}, \"bufferView\": 0,",
        ),
        (
            "\"bufferView\": 0,",
            "\"sparse\": {\"count\": 1, \"indices\": {\"bufferView\": 0, \"componentType\": 5125}, \
             \"values\": {\"bufferView\": 0}},",
        ),
    ] {
        assert!(json.contains(from), "the seed has no {from}");
        let input = json.replacen(from, to, 1);
        expect_robust(Target::Gltf, &format!("{from} -> {to}"), input.as_bytes());
    }
    // A node that is its own child (validation must refuse the cycle).
    let cyclic = json.replacen("\"mesh\": 0,", "\"mesh\": 0, \"children\": [0],", 1);
    expect_robust(
        Target::Gltf,
        "a node that is its own child",
        cyclic.as_bytes(),
    );
    // Ten thousand nested arrays.
    let deep = format!(
        "{{\"asset\": {}}}",
        bytes::deep_nesting("[", "0", "]", 10_000)
    );
    expect_robust(Target::Gltf, "10 000 nested arrays", deep.as_bytes());
}

#[test]
fn gltf_errors_say_where() {
    for input in [
        &b""[..],
        b"{not json",
        b"glTF\x02\0\0\0",
        b"glTF\x02\0\0\0\x0b\0\0\0JSON",
    ] {
        let result = station_model::import::import_bytes(
            station_model::import::Format::Gltf,
            input,
            None,
            station_model::import::ImportOptions::defaults_for(station_model::import::Format::Gltf),
        );
        let e = result.unwrap_err();
        malformed_inputs::check_import_error(Target::Gltf, &e).unwrap();
        assert!(e.to_string().contains("Gltf"), "{e}");
    }
    // A header whose length is shorter than itself says so, and where.
    let err = station_model::import::import_bytes(
        station_model::import::Format::Gltf,
        b"glTF\x02\0\0\0\x0b\0\0\0JSON",
        None,
        station_model::import::ImportOptions::defaults_for(station_model::import::Format::Gltf),
    )
    .unwrap_err()
    .to_string();
    assert!(
        err.contains("total length of 11 bytes") && err.contains("byte 8"),
        "{err}"
    );
}

/// Found by the harness and by reading the gltf crate's sources: each of
/// these made it panic (some in every build).
#[test]
fn gltf_refusals_say_which_mesh_buffer_or_accessor() {
    let import = |text: &str| {
        let format = station_model::import::Format::Gltf;
        station_model::import::import_bytes(
            format,
            text.as_bytes(),
            None,
            station_model::import::ImportOptions::defaults_for(format),
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    };
    let triangle = malformed_inputs::gltf_triangle();
    let strip = malformed_inputs::gltf_strip_tree();
    let cases: [(&str, &str, &str, &[&str]); 8] = [
        (
            // gltf-json indexes the accessor list unchecked while it
            // validates (a panic in every build).
            &triangle,
            "\"POSITION\": 0",
            "\"POSITION\": 1",
            &[
                "mesh 0, primitive 0",
                "its POSITION names accessor 1, but the file has 1 accessor(s)",
            ],
        ),
        (
            &triangle,
            "\"uri\": \"data:application/octet-stream;base64,",
            "\"uri\": \"%FF%FE.bin\", \"x\": \"",
            &["buffer 0", "%FF%FE.bin", "UTF-8"],
        ),
        (
            &triangle,
            "\"componentType\": 5126",
            "\"componentType\": 5121",
            &["mesh 0", "POSITION accessor 0", "VEC3 of FLOAT"],
        ),
        (
            &strip,
            "\"componentType\": 5123",
            "\"componentType\": 5126",
            &["mesh 0", "index accessor 1", "unsigned integers"],
        ),
        (
            &triangle,
            "\"count\": 3",
            "\"count\": 0",
            &["accessor 0", "count 0"],
        ),
        (
            &triangle,
            "\"byteLength\": 36}",
            "\"byteLength\": 36, \"byteStride\": 4}",
            &["accessor 0", "byteStride is 4"],
        ),
        (
            &triangle,
            "\"count\": 3",
            "\"count\": 18446744073709551615",
            &["accessor 0", "claims 18446744073709551615 elements"],
        ),
        (
            &triangle,
            "\"bufferView\": 0, \"componentType\": 5126, \"count\": 3,",
            "\"sparse\": {\"count\": 1, \"indices\": {\"bufferView\": 0, \"componentType\": 5125}, \
             \"values\": {\"bufferView\": 0}}, \"componentType\": 5126, \"count\": 4294967295,",
            &["accessor 0", "no buffer view", "4294967295 elements"],
        ),
    ];
    for (seed, from, to, expected) in cases {
        assert!(seed.contains(from), "the seed has no {from}");
        let err = import(&seed.replacen(from, to, 1)).unwrap_err();
        assert!(err.contains("Gltf"), "{err}");
        for part in expected {
            assert!(err.contains(part), "{part:?} missing from: {err}");
        }
    }
    // A relative file name that does decode is not refused by the check
    // (it fails later only because no folder was given for it).
    let named = triangle.replacen(
        "\"uri\": \"data:application/octet-stream;base64,",
        "\"uri\": \"part%20one.bin\", \"x\": \"",
        1,
    );
    let err = import(&named).unwrap_err();
    assert!(!err.contains("UTF-8"), "{err}");
}

#[test]
fn obj_index_beyond_any_line_is_refused_with_its_line() {
    // Found by obj_hostile_counts_are_handled: tobj overflowed on a huge
    // normal index (kept in tests/corpus/malformed/obj/).
    let text = "v 0 0 0\nv 1 0 0\nv 0 1 0\nvn 0 0 1\nf 1//1 2//1 3//9223372036854775807\n";
    let err = station_model::import::import_bytes(
        station_model::import::Format::Obj,
        text.as_bytes(),
        None,
        station_model::import::ImportOptions::defaults_for(station_model::import::Format::Obj),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("Obj") && err.contains("line 5"), "{err}");
    assert!(err.contains("9223372036854775807"), "{err}");
    // Relative indices within range still read.
    let ok = "v 0 0 0\nv 1 0 0\nv 0 1 0\nvn 0 0 1\nf -3//-1 -2//-1 -1//-1\n";
    let read = station_model::import::import_bytes(
        station_model::import::Format::Obj,
        ok.as_bytes(),
        None,
        station_model::import::ImportOptions::defaults_for(station_model::import::Format::Obj),
    )
    .unwrap();
    assert_eq!(read.mesh.triangle_count(), 1);
}

// ---- The harness itself, and inputs that once broke a reader -----------------

#[test]
fn every_seed_is_read() {
    for target in Target::ALL {
        for (name, seed) in target.seeds() {
            assert_eq!(
                guarded(target, &seed),
                Ok(()),
                "{} seed {name}",
                target.name()
            );
            if let Some(format) = target.format() {
                let read = station_model::import::import_bytes(
                    format,
                    &seed,
                    None,
                    station_model::import::ImportOptions::defaults_for(format),
                );
                assert!(
                    read.is_ok(),
                    "{} seed {name}: {:?}",
                    target.name(),
                    read.err()
                );
            }
        }
    }
}

#[test]
fn the_oracle_can_fail() {
    // A message without its line, a panic and a hang are all failures.
    assert!(check_part21_message("bad number").is_err());
    assert!(check_part21_message("line 0: x").is_err());
    assert!(check_part21_message("line 3: bad number").is_ok());
    let panicked = match run_guarded(|| -> u8 { panic!("planted") }, LIMIT) {
        Outcome::Panicked(m) => m,
        other => panic!("expected a panic, got {other:?}"),
    };
    assert_eq!(panicked, "planted");
    let e = station_model::import::ImportError::Parse {
        format: station_model::import::Format::Obj,
        message: "Some(oops)".to_owned(),
    };
    assert!(malformed_inputs::check_import_error(Target::Obj, &e).is_err());
    let e = station_model::import::ImportError::Io("x".to_owned());
    assert!(malformed_inputs::check_import_error(Target::Obj, &e).is_err());
    // STEP and SAT errors must say where, or be a known whole-file fact.
    let own = |format, message: &str| station_model::import::ImportError::Parse {
        format,
        message: message.to_owned(),
    };
    let sat = station_model::import::Format::Sat;
    let step = station_model::import::Format::Step;
    for (target, e, ok) in [
        (Target::Sat, own(sat, "SAT: something went wrong"), false),
        (
            Target::Sat,
            own(sat, "the SAT records are malformed (a bad token)"),
            false,
        ),
        (
            Target::Sat,
            own(sat, "the SAT records are malformed (record 7 is short)"),
            true,
        ),
        (
            Target::Sat,
            own(sat, "not a readable SAT file (the header is odd)"),
            false,
        ),
        (Target::Sat, own(sat, "the SAT file holds no body"), true),
        (
            Target::Step,
            own(step, "the tessellated geometry is invalid: it is bad"),
            false,
        ),
        (
            Target::Step,
            own(step, "the tessellated geometry is invalid: vertex 3 is NaN"),
            true,
        ),
        (Target::Step, own(step, "the STEP reader gave up"), false),
    ] {
        assert_eq!(
            malformed_inputs::check_import_error(target, &e).is_ok(),
            ok,
            "{e}"
        );
    }
    // Every name, extension and tag maps back to its target.
    for t in Target::ALL {
        assert_eq!(Target::from_name(t.name()), Some(t));
        assert_eq!(Target::from_extension(t.extension()), Some(t));
        assert_eq!(Target::from_tag(t.tag()), Some(t));
    }
}

/// `tests/corpus/malformed/<target>/*`: inputs that once broke a reader,
/// each kept with a note of what it broke. Each must now be handled.
#[test]
fn corpus_inputs_stay_fixed() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/malformed");
    let mut replayed = 0;
    for target in Target::ALL {
        let folder = root.join(target.name());
        let Ok(listing) = std::fs::read_dir(&folder) else {
            continue;
        };
        let mut files: Vec<PathBuf> = listing.filter_map(|e| e.ok().map(|e| e.path())).collect();
        files.sort();
        for path in files {
            if path.extension().and_then(|e| e.to_str()) == Some("txt") {
                continue; // the note beside an input
            }
            let input = std::fs::read(&path).unwrap();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            expect_robust(target, &format!("corpus file {name}"), &input);
            replayed += 1;
        }
    }
    // The count is checked so that a moved folder does not pass silently.
    assert_eq!(replayed, CORPUS_FILES, "corpus files replayed");
}

/// How many inputs `tests/corpus/malformed/` holds.
const CORPUS_FILES: usize = 8;

/// Each corpus input is now refused - the whole file, or the faces at
/// fault with a note - with a message that says where.
#[test]
fn corpus_findings_are_refused_with_where() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/malformed");
    let cases = [
        (
            station_model::import::Format::Obj,
            "obj/tobj-relative-normal-index-overflow.obj",
            &[
                "line 11",
                "the index -129 in '3/3/-129'",
                "before the first normal (1 so far)",
            ][..],
        ),
        (
            station_model::import::Format::Gltf,
            "gltf/glb-total-length-zero.gltf",
            &["total length of 0 bytes", "byte 8"],
        ),
        (
            station_model::import::Format::Gltf,
            "gltf/accessor-count-zero.gltf",
            &["mesh 0", "POSITION accessor 0", "count 0"],
        ),
        (
            station_model::import::Format::Gltf,
            "gltf/position-accessor-missing.gltf",
            &[
                "mesh 0, primitive 0",
                "its POSITION names accessor 4294967295, but the file has 1 accessor(s)",
            ],
        ),
        (
            station_model::import::Format::Sat,
            "sat/coedge-chain-never-closes.sat",
            &[
                "the coedges of loop 59 do not close",
                "coedge 63 comes back",
            ],
        ),
        (
            station_model::import::Format::Sat,
            "sat/vertex-1e308-on-cylinder.sat",
            &["face 57: a boundary point lies 1e308 mm from the origin, beyond the 1e9 mm"],
        ),
        (
            station_model::import::Format::Step,
            "step/cylinder-radius-1e308.step",
            &["its surface reaches 1e308 mm (placement or radius), beyond the 1e9 mm"],
        ),
        (
            station_model::import::Format::Step,
            "step/cylinder-radius-f64-max.step",
            &["its surface reaches 1.7976931348623157e308 mm"],
        ),
    ];
    for (format, file, expected) in cases {
        let input = std::fs::read(root.join(file)).unwrap();
        let text = match station_model::import::import_bytes(
            format,
            &input,
            None,
            station_model::import::ImportOptions::defaults_for(format),
        ) {
            Ok(read) => read.notes.join("; "),
            Err(e) => e.to_string(),
        };
        for part in expected {
            assert!(text.contains(part), "{file}: {part:?} missing from: {text}");
        }
    }
}

/// SAT messages show what the file holds, never the reader's debug forms
/// (found by the fuzzer: "found Some(Word(\"1.0I\"))", "sense None").
#[test]
fn sat_messages_show_the_file_text() {
    let seed = String::from_utf8(Target::Sat.seeds()[0].1.clone()).unwrap();
    let cases = [
        (
            "plane-surface $-1 -1 0.0",
            "plane-surface $-1 -1 x0.0",
            "plane-surface: a number expected, found 'x0.0'",
        ),
        (
            "forward single #",
            "sideways single #",
            "has the sense 'sideways' (forward or reversed expected)",
        ),
    ];
    for (from, to, expected) in cases {
        assert!(seed.contains(from), "the seed has no {from}");
        let text = seed.replacen(from, to, 1);
        let read = station_model::import::import_bytes(
            station_model::import::Format::Sat,
            text.as_bytes(),
            None,
            station_model::import::ImportOptions::defaults_for(station_model::import::Format::Sat),
        );
        let shown = match read {
            Ok(r) => r.notes.join("; "),
            Err(e) => e.to_string(),
        };
        assert!(
            shown.contains(expected),
            "{expected:?} missing from: {shown}"
        );
        assert!(
            !shown.contains("Some(") && !shown.contains("None"),
            "{shown}"
        );
    }
}

/// Part 21 messages show tokens as the file spells them.
#[test]
fn part21_messages_show_the_file_text() {
    let text = step_with_data("#1=X(1.,2.);\n#2=Y(#1,\n#1 #1);");
    let err = station_model::step::part21::parse(&text)
        .unwrap_err()
        .to_string();
    assert_eq!(err, "line 8: expected ',' or ')', found '#1'");
    let err = station_model::step::part21::parse(&step_with_data("#1=X(1.);;"))
        .unwrap_err()
        .to_string();
    assert!(
        err.ends_with("expected an instance or ENDSEC, found ';'"),
        "{err}"
    );
}
