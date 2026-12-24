//! The first run (scenario SC-M0-02): the sample OpenStation carries opens
//! as a station that is saved nowhere and runs its program at once, from
//! the engine (`sample.open`, `simulate`) and from the window's welcome
//! card (its button, then F5). Settings are in memory and nothing is
//! written to the user's folders (docs/decisions.md, package REL-a5).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use eframe::egui;
use openstation_app::agent::{self, Approval, Env, Next};
use openstation_app::api::{self, Call, CmdKind, Ctx, Outcome};
use openstation_app::hook::AppAutomation;
use openstation_app::i18n::{WorkText as W, tw};
use openstation_app::samples;
use openstation_app::settings::{PermissionMode, Settings};
use openstation_app::ui::{Startup, testkit::Headless};
use std::path::{Path, PathBuf};

/// A file of the PlasmaCut-01 demo in the repository.
fn plasmacut(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("e2e")
        .join("northstar")
        .join("plasmacut-01")
        .join(file)
}

/// Run a command as a script does, with these settings (in memory).
fn run(app: &mut AppAutomation, settings: &mut Settings, line: &str) -> Result<Outcome, String> {
    let call = Call::parse(line).map_err(|e| e.message)?;
    let mut ctx = Ctx {
        app,
        settings: Some(settings),
    };
    api::run(&mut ctx, &call).map_err(|e| e.message)
}

// ---- The engine ---------------------------------------------------------------

/// SC-M0-02, engine half: GIVEN a fresh program with settings in memory,
/// WHEN `sample.open` and then `simulate`, THEN the station has the
/// sample's robot, the plate and its paths, no file path, a program that
/// builds, and a run without error whose I/O trace, cycle time and cuts
/// are the ones `expected.json` names; a name that is no sample is refused
/// with the three names.
#[test]
fn sc_m0_02_first_run_opens_the_sample_and_simulates() {
    let mut app = AppAutomation::default();
    let mut settings = Settings::in_memory();
    let opened = run(&mut app, &mut settings, "sample.open").unwrap();
    assert!(opened.reloaded, "{}", opened.message);
    assert!(
        opened.message.contains("PlasmaCut-01"),
        "{}",
        opened.message
    );
    let s = &app.state;
    assert_eq!(
        s.robot.as_ref().map(|r| r.description.id),
        Some("irb4600-40-2.55")
    );
    assert!(s.object_by_name(samples::PLASMA_PLATE).is_ok());
    assert!(!s.program.paths.is_empty(), "the sample has no paths");
    assert_eq!(s.station_path, None);
    assert!(!s.is_dirty());

    let checked = run(&mut app, &mut settings, "program.check").unwrap();
    assert!(
        checked.message.starts_with("builds"),
        "{}: {:?}",
        checked.message,
        checked.rows
    );

    let ran = run(&mut app, &mut settings, "simulate").unwrap();
    let sim = app.last_sim.as_ref().expect("a run is kept");
    assert!(sim.report.error.is_none(), "{:?}", sim.report.error);
    assert!(sim.report.cycle_time_s > 0.0, "{}", ran.message);
    // The arc's signal changes, the cycle time and the cuts as the
    // committed expectations name them (the same file the headless
    // north-star run checks).
    let expected = plasmacut("expected.json");
    let said = run(
        &mut app,
        &mut settings,
        &format!("sim.expect path=\"{}\"", expected.display()),
    )
    .unwrap();
    assert!(said.message.contains("io"), "{}", said.message);
    assert!(said.message.contains("(9 check(s))"), "{}", said.message);
    let trace = run(&mut app, &mut settings, "io.trace").unwrap();
    let rows = trace.rows.join("\n");
    assert!(
        rows.contains("doTorchOn") && rows.contains("diArcOk"),
        "{rows}"
    );

    // The demo station opens and runs the same way (it has no I/O).
    run(&mut app, &mut settings, "sample.open name=demo").unwrap();
    assert_eq!(app.state.station_path, None);
    run(&mut app, &mut settings, "simulate").unwrap();
    assert!(
        app.last_sim
            .as_ref()
            .is_some_and(|s| s.report.error.is_none())
    );

    // A name that is no sample: the three names, nothing replaced.
    let before = app.state.station_name.clone();
    let refused = run(&mut app, &mut settings, "sample.open name=nope").unwrap_err();
    for name in samples::SAMPLE_NAMES {
        assert!(refused.contains(name), "{name}: {refused}");
    }
    assert_eq!(app.state.station_name, before);
    // The settings were not touched by any of it.
    assert!(settings.welcome() && !settings.kept_on_disk());
}

/// The sample replaces a station that has a file as `open` does, but has
/// no file itself: Save asks where, and Open recent is left alone.
#[test]
fn sample_opens_without_a_file_path() {
    let mut app = AppAutomation::default();
    let mut settings = Settings::in_memory();
    run(
        &mut app,
        &mut settings,
        &format!("open path=\"{}\"", plasmacut("bare.ostation").display()),
    )
    .unwrap();
    assert!(app.state.station_path.is_some());
    let listed = app.recent.paths().to_vec();
    assert_eq!(listed.len(), 1);

    run(&mut app, &mut settings, "sample.open name=plasmacut-01").unwrap();
    assert_eq!(app.state.station_path, None);
    assert_eq!(app.state.station_name.as_deref(), Some("PlasmaCut-01"));
    assert!(!app.state.is_dirty());
    assert_eq!(app.recent.paths(), listed.as_slice());
    let save = run(&mut app, &mut settings, "save").unwrap_err();
    assert!(save.contains("path="), "{save}");
}

/// File > Open sample cell is `sample.open name=cell` now, in the engine and
/// in the window (`--sample-cell`): the synthetic backup opens as the
/// station, as before.
#[test]
fn sample_cell_still_opens_through_the_engine() {
    let mut app = AppAutomation::default();
    let mut settings = Settings::in_memory();
    let opened = run(&mut app, &mut settings, "sample.open name=cell").unwrap();
    assert!(opened.reloaded);
    let cell = app.state.cell.as_ref().expect("the sample cell is open");
    assert!(!cell.modules.is_empty());
    assert!(cell.build.is_clean(), "the sample cell builds clean");
    assert_eq!(cell.origin, samples::sample_cell_dir());

    let mut h = Headless::new(Startup {
        sample_cell: true,
        ..Startup::default()
    });
    h.frames(2);
    assert!(h.app.automation.state.cell.is_some());
    assert!(
        h.console_commands()
            .iter()
            .any(|c| c == "sample.open name=cell"),
        "{:?}",
        h.console_commands()
    );
    // A start that opened something shows no welcome card.
    assert!(!h.welcome_card_open());
}

/// `sample.open` replaces the station (File: an AI client always asks; it
/// is never tried on a copy); `welcome` is a preference (Setting: not
/// reading, not an undo step).
#[test]
fn sample_commands_have_their_kinds() {
    let open = api::find("sample.open").unwrap();
    assert_eq!(open.kind, CmdKind::File);
    assert!(open.edits);
    assert!(agent::always_asks(open));
    assert!(!agent::tried_on_copy(open));
    let welcome = api::find("welcome").unwrap();
    assert_eq!(welcome.kind, CmdKind::Setting);
    assert!(!welcome.edits);
    assert!(!agent::is_reading(welcome));
    assert!(!agent::always_asks(welcome));
}

/// An AI client's `sample_open` waits for the user even in Auto, nothing
/// replaced meanwhile, and the tool says it replaces what is open.
#[test]
fn sample_open_always_asks_in_mcp() {
    let tools = agent::tools();
    let tool = tools
        .iter()
        .find(|t| t["name"] == "sample_open")
        .expect("sample.open is offered as a tool");
    assert_eq!(tool["annotations"]["destructiveHint"], true);
    assert_eq!(tool["annotations"]["readOnlyHint"], false);
    assert!(
        tool["description"]
            .as_str()
            .is_some_and(|d| d.contains("the user is always asked first")),
        "{tool}"
    );
    let mut app = AppAutomation::default();
    let before = app.state.station_name.clone();
    let call = mcp::ToolCall {
        name: "sample_open".to_owned(),
        arguments: mcp::Map::new(),
        answers: mcp::Map::new(),
        can_ask: true,
        client: "test".to_owned(),
    };
    let auto = Env {
        mode: PermissionMode::Auto,
        window: true,
    };
    let next = agent::call(&mut app, &auto, &call);
    assert!(
        matches!(next, Next::Approve(Approval { files: true, .. })),
        "{next:?}"
    );
    assert_eq!(app.state.station_name, before);
}

/// `welcome show=` sets the preference where there is one; a script (no
/// settings) is refused with a sentence and changes nothing of the user's.
#[test]
fn welcome_command_sets_the_preference_only_where_there_is_one() {
    let mut app = AppAutomation::default();
    let mut settings = Settings::in_memory();
    let off = run(&mut app, &mut settings, "welcome show=false").unwrap();
    assert!(!settings.welcome(), "{}", off.message);
    run(&mut app, &mut settings, "welcome show=on").unwrap();
    assert!(settings.welcome());
    let bad = run(&mut app, &mut settings, "welcome show=perhaps").unwrap_err();
    assert!(bad.contains("show=perhaps"), "{bad}");
    let missing = run(&mut app, &mut settings, "welcome").unwrap_err();
    assert!(missing.contains("show="), "{missing}");
    let mut ctx = Ctx {
        app: &mut app,
        settings: None,
    };
    let refused = api::run(&mut ctx, &Call::new("welcome").with("show", "false")).unwrap_err();
    assert!(refused.message.contains("no window"), "{}", refused.message);
}

// ---- The window ---------------------------------------------------------------

/// SC-M0-02, window half: the card of a first start (`--demo-menu
/// welcome`) opens the sample with its button, F5 runs it, the hint moves
/// from "press Run" to the cycle time, and the card's preference goes off
/// after that first run (in memory).
#[test]
fn sc_m0_02_welcome_card_opens_the_sample_in_the_window() {
    let mut h = Headless::new(Startup {
        demo_menu: Some("welcome".to_owned()),
        ..Startup::default()
    });
    h.frames(3);
    assert!(h.welcome_card_open());
    let texts = h.texts();
    for want in [
        tw(W::WelcomeTitle),
        tw(W::WelcomeSample),
        tw(W::WelcomeNew),
        tw(W::WelcomeOpen),
    ] {
        assert!(texts.iter().any(|t| t == want), "{want} not drawn");
    }
    assert_eq!(
        h.checkbox(tw(W::WelcomeShowAtStart)).map(|c| c.ticked),
        Some(true)
    );

    assert!(h.click_text(tw(W::WelcomeSample)));
    assert!(!h.welcome_card_open());
    assert!(
        h.console_commands()
            .iter()
            .any(|c| c == "sample.open name=plasmacut-01"),
        "{:?}",
        h.console_commands()
    );
    let state = &h.app.automation.state;
    assert_eq!(state.station_path, None);
    assert_eq!(state.station_name.as_deref(), Some("PlasmaCut-01"));
    assert_eq!(h.document_name(), "PlasmaCut-01 (sample)");
    h.frames(2);
    assert!(
        h.texts().iter().any(|t| t == tw(W::HintPressRun)),
        "the hint to press Run is not drawn"
    );
    // The menu bar's name of what is open says "(sample)" as the title does.
    assert!(
        h.texts().iter().any(|t| t == "PlasmaCut-01 (sample)"),
        "the menu bar does not say the station is the sample"
    );

    h.press_key(egui::Key::F5, egui::Modifiers::NONE);
    assert!(h.settle());
    let sim = h
        .app
        .automation
        .last_sim
        .as_ref()
        .expect("F5 ran the sample");
    assert!(sim.report.error.is_none(), "{:?}", sim.report.error);
    let cycle = format!("{:.2}", sim.report.cycle_time_s);
    h.frames(2);
    let done = openstation_app::i18n::fill(tw(W::HintDone), &[&cycle]);
    assert!(h.texts().contains(&done), "{done:?} not drawn");
    // The first run of the sample turned the card off, through the engine.
    assert!(!h.welcome_at_start());
    assert!(
        h.console_commands()
            .iter()
            .any(|c| c == "welcome show=false"),
        "{:?}",
        h.console_commands()
    );
}

/// The strip under the ribbon closed before the sample's first run: that
/// run still turns the card off (the preference does not hang on the
/// strip), and the strip stays closed.
#[test]
fn first_run_turns_the_card_off_after_the_strip_was_closed() {
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    assert!(h.welcome_at_start());
    h.type_line("sample.open");
    h.frames(2);
    let hint_at = *h
        .text_centres(tw(W::HintPressRun))
        .first()
        .expect("the hint to press Run is drawn");
    // The strip's own Close button: the "Close" on the hint's line.
    let close = h
        .text_centres(tw(W::HintClose))
        .into_iter()
        .min_by(|a, b| (a.y - hint_at.y).abs().total_cmp(&(b.y - hint_at.y).abs()))
        .expect("the strip's Close button is drawn");
    assert!((close.y - hint_at.y).abs() < 8.0, "{close:?} {hint_at:?}");
    h.click_at(close);
    h.frames(2);
    assert!(!h.texts().iter().any(|t| t == tw(W::HintPressRun)));

    h.press_key(egui::Key::F5, egui::Modifiers::NONE);
    assert!(h.settle());
    let sim = h
        .app
        .automation
        .last_sim
        .as_ref()
        .expect("F5 ran the sample");
    assert!(sim.report.error.is_none(), "{:?}", sim.report.error);
    let done = openstation_app::i18n::fill(
        tw(W::HintDone),
        &[&format!("{:.2}", sim.report.cycle_time_s)],
    );
    h.frames(2);
    assert!(!h.welcome_at_start(), "the first run turns the card off");
    assert!(
        h.console_commands()
            .iter()
            .any(|c| c == "welcome show=false"),
        "{:?}",
        h.console_commands()
    );
    // The closed strip does not come back with the cycle time.
    assert!(!h.texts().contains(&done), "{done:?} drawn");
}

/// File > Open sample lists the three samples; each entry runs its
/// `sample.open` (clicked with the pointer, as a user does).
#[test]
fn file_menu_opens_the_samples_through_the_engine() {
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    let open_from_menu = |h: &mut Headless, entry: &str| {
        assert!(h.click_text("File"), "the File menu");
        h.frames(2);
        assert!(h.click_text(tw(W::MenuOpenSample)), "File > Open sample");
        // The submenu opens and fades in.
        h.frames(30);
        // The submenu is drawn last ("Demo station" is also the name shown
        // for the start station).
        let at = *h
            .text_centres(entry)
            .last()
            .unwrap_or_else(|| panic!("{entry}: {:?}", h.texts()));
        h.click_at(at);
        h.frames(2);
    };
    open_from_menu(&mut h, tw(W::MenuSampleDemo));
    assert_eq!(
        h.console_commands().last().map(String::as_str),
        Some("sample.open name=demo")
    );
    // The demo station has no name of its own: the window's usual name for
    // it, not an empty name with "(sample)".
    assert_eq!(
        h.document_name(),
        openstation_app::i18n::te(openstation_app::i18n::EditText::TitleDemo)
    );
    open_from_menu(&mut h, tw(W::MenuSamplePlasma));
    assert_eq!(
        h.console_commands().last().map(String::as_str),
        Some("sample.open name=plasmacut-01")
    );
    assert_eq!(h.document_name(), "PlasmaCut-01 (sample)");
    assert!(h.texts().iter().any(|t| t == tw(W::HintPressRun)));
}

/// A verification run never shows the card on its own, Help > Welcome
/// opens it without changing the preference, its check box sets the
/// preference through the engine and leaves it up, Esc closes it.
#[test]
fn welcome_card_in_the_window_follows_its_commands() {
    let mut h = Headless::new(Startup::default());
    h.frames(3);
    assert!(!h.welcome_card_open());
    assert!(!h.texts().iter().any(|t| t == tw(W::WelcomeTitle)));

    h.type_line("help.welcome");
    h.frames(2);
    assert!(h.welcome_card_open());
    assert!(h.welcome_at_start());

    assert!(h.click_text(tw(W::WelcomeShowAtStart)));
    assert!(!h.welcome_at_start());
    assert!(
        h.welcome_card_open(),
        "the card's own check box keeps it up"
    );
    assert!(
        h.console_commands()
            .iter()
            .any(|c| c == "welcome show=false"),
        "{:?}",
        h.console_commands()
    );

    h.press_key(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!h.welcome_card_open());

    // Typed: true opens it, false closes it.
    h.type_line("welcome show=true");
    assert!(h.welcome_card_open() && h.welcome_at_start());
    h.type_line("welcome show=false");
    assert!(!h.welcome_card_open() && !h.welcome_at_start());
}
