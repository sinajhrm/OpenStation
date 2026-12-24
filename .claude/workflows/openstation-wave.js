export const meta = {
  name: 'openstation-wave',
  description: 'Build one wave of OpenStation work packages: each lane implements its packages in order, every package is reviewed by a second agent and fixed, one commit per package',
  phases: [
    { title: 'Implement', detail: 'one agent per lane writes the package in its own checkout and build folder (Opus by default, Fable for the hard packages)' },
    { title: 'Review', detail: 'a second agent checks the commit against the brief and the rules', model: 'opus' },
    { title: 'Fix', detail: 'the findings are fixed and the tests re-run' },
  ],
}

// args: { wave, today, scratch, main, tracks: [{ name, kind: 'lib'|'app', jobs, lane, target, branch,
//   packages: [{ id, brief, size, title, note, model ('fable' only for the hard ones; Opus otherwise),
//     resume (uncommitted work of an interrupted author is in the checkout),
//     built (the author's result object: skip the author), review (a review's result: skip the review),
//     fixResume (uncommitted work of an interrupted fixer is in the checkout),
//     rereviewMajors (review again after fixing major findings, not only blockers) }] }] }
const A = args || {}
const TRACKS = A.tracks || []
const SCRATCH = A.scratch
const MAIN = A.main
const TODAY = A.today || ''
const WAVE = A.wave || 'wave'

function envBlock(t) {
  return `Set-Location '${t.lane}'; $env:PATH="$env:USERPROFILE\\.cargo\\bin;$env:PATH"; $env:CARGO_TARGET_DIR='${t.target}'; $env:CARGO_BUILD_JOBS='${t.jobs}'; $env:CARGO_PROFILE_DEV_DEBUG='line-tables-only'; $env:CARGO_PROFILE_TEST_DEBUG='line-tables-only'; $env:CARGO_INCREMENTAL='1'`
}

function common(t, p) {
  return `
You work on OpenStation, a Rust robot programming and simulation workbench (ABB RAPID first). CLAUDE.md is loaded for you: its hard rules apply (no invented facts, test honesty, no unwrap/expect/panic on user paths, an engine command for every feature). Today is ${TODAY}.

WORK PACKAGE: ${p.id} - ${p.title}
BRIEF: ${t.lane}\\docs\\plan\\${p.brief}.md   (find the section for ${p.id})
DECISIONS AND WORKING RULES: ${t.lane}\\docs\\plan\\README.md
${p.note ? `LEAD NOTE FOR THIS PACKAGE (it wins over the brief where they differ): ${p.note}` : ''}

YOUR CHECKOUT (a git worktree): ${t.lane}
YOUR BRANCH: ${t.branch}
YOUR BUILD FOLDER: ${t.target}
It is the ONLY place you may create or change files. The folder you were started in (${MAIN}) is the main checkout and is OFF LIMITS: never edit, build or run git there. Other agents work in other lane folders at the same time; never touch those either.

EVERY PowerShell call that runs cargo or git starts with exactly this line (the shell does not keep variables between calls):
  ${envBlock(t)}
and every cargo command takes: --offline --target x86_64-pc-windows-msvc
  for example: cargo test -p kine --offline --target x86_64-pc-windows-msvc
${t.kind === 'lib'
    ? `This lane builds SMALL CRATES ONLY. Never build, check or test the package openstation-app here, and never run a --workspace cargo command (the app does not fit this lane's time and memory). Use -p <crate> for each crate you change and for the small crates that depend on it (kine, virtual-controller, viewport, backup, station-model, rapid-core, program-ir, controller-comms, ai-core, mcp, automation-api). Because you cannot build the app, do NOT change or remove a public item other crates use unless the brief tells you to; add beside it. If the brief requires such a change, make it and list every changed public item in your report.`
    : `This lane builds the app. Prefer targeted commands while working (cargo check -p openstation-app --all-targets; cargo test -p openstation-app --lib <filter>; cargo test -p openstation-app --test <file>). Before you report, run the app's whole test set once (cargo test -p openstation-app) plus the tests of every other crate you changed.`}
Do not run the launcher (openstation.cmd / openstation.sh): it builds into a shared folder. Do not stop any process you did not start; the owner's own OpenStation is running on this PC. This PC is short on memory: if a build fails with an out-of-memory or paging-file message, that is not a code error; run it again with $env:CARGO_BUILD_JOBS='2'.
Edit files with the Read / Edit / Write tools using absolute paths under ${t.lane} (files are UTF-8 without BOM, LF line endings; never write source files through shell redirection). EVERY path you give to any tool or command is absolute and under ${t.lane} (or under the scratch folder): a relative path in a .NET call such as [IO.File]::WriteAllText or in a script is resolved against the folder you were started in, which is the main checkout, and has already overwritten a file there once. When you break code on purpose to show that a test can fail, do it with the Edit tool on the absolute path and put it back the same way; before you commit, git diff must show only what you mean to commit. Do not spawn subagents. Do not push. Do not change git configuration.

PUBLIC REPOSITORY: everything you commit is world-readable. Nothing personal or machine-specific may enter any file: no user names, no absolute paths with a user folder (your lane path and scratch paths must never appear in a file), no host names, nothing about the owner or the owner's robot cell beyond what the docs already say. Never open RobotStudioExampleFiles/ anywhere.

NUMBERS ON EVERY SYSTEM: CI runs every test on Windows, Linux and macOS, and their math libraries round sin, cos, atan2 and the like differently in the last bits (a CI run failed on exactly this; so did a test on another Windows machine). A test never compares a computed floating-point result with a stored value bit for bit, as text with all its digits, or through a hash: it compares within a tolerance that the test states. Values that involve no math-library call (literals, sums and products of them) may be compared exactly, and so may two results computed in the same test run. Golden files (the virtual controller's, and golden traces of its runs kept by the app) have their own rule: the module comment of crates/fuzzkit/src/golden.rs (fuzzkit::golden; the virtual controller's tests reach it as common::golden). Use that helper, do not write another, and do not edit it.

THE WINDOW AND THE LOG (app packages; lead notes L36 and L38 in docs/plan/README.md): (1) What you paint into the 3D view is painted AFTER the scene's paint callback in ui.rs: what is painted before it lies under the 3D picture in the real window, and a window test without a renderer cannot see that (the 3D view stops before the scene there). Add your call next to the other overlays after the callback, extend or copy the order test ui::collmatrix::tests::the_labels_are_painted_over_the_scene for it, and say in your notes which screenshot the lead must look at and what it must show. (2) A path of the window that runs a command's parts itself instead of api::run (it plans on the window's thread, works on another thread and ends back on the window's thread, as collision.check, ext.python and the backup.* commands do) gives the engine's refusals first (api::check_call before any refusal of its own) and writes the engine's log lines (api::log_call when it starts, api::log_failure when it is refused or fails at its end, each call once); add its lines to the window test of tests/diagnostics.rs (take your turn there with turn(): its tests share the process's logger). (3) No log line may hold a word the user typed where a command's or an argument's name belongs: log a call by Call::outline, keep a refusal's text only for a call whose words are known (Call::words_known), and never put a call's text into a task label before api::check_call accepted it.
`
}

const IMPL_SCHEMA = {
  type: 'object',
  properties: {
    package: { type: 'string' },
    status: { type: 'string', enum: ['done', 'partial', 'blocked'] },
    base_sha: { type: 'string', description: 'HEAD before your commit' },
    head_sha: { type: 'string', description: 'your commit' },
    commit_subject: { type: 'string' },
    summary: { type: 'string', description: 'at most 100 words: what was built' },
    files_changed: { type: 'integer' },
    lines_added: { type: 'integer' },
    tests: {
      type: 'array',
      items: {
        type: 'object',
        properties: { command: { type: 'string' }, result_line: { type: 'string', description: 'the real "test result: ..." line(s) or the failure' } },
        required: ['command', 'result_line'],
      },
    },
    clippy_clean: { type: 'boolean' },
    fmt_clean: { type: 'boolean' },
    boxes_claimed: { type: 'array', items: { type: 'string' } },
    stubbed: { type: 'array', items: { type: 'string' } },
    unverified: { type: 'array', items: { type: 'string' } },
    deviations: { type: 'array', items: { type: 'string' } },
    public_api_changes: { type: 'array', items: { type: 'string' } },
    blocked_reason: { type: 'string' },
  },
  required: ['package', 'status', 'base_sha', 'head_sha', 'summary', 'tests', 'clippy_clean', 'fmt_clean', 'stubbed', 'unverified', 'deviations'],
}

const REVIEW_SCHEMA = {
  type: 'object',
  properties: {
    package: { type: 'string' },
    verdict: { type: 'string', enum: ['pass', 'fix-needed'] },
    tests_rerun: { type: 'array', items: { type: 'object', properties: { command: { type: 'string' }, result_line: { type: 'string' } }, required: ['command', 'result_line'] } },
    findings: {
      type: 'array',
      items: {
        type: 'object',
        properties: {
          severity: { type: 'string', enum: ['blocker', 'major', 'minor'] },
          file: { type: 'string' },
          line: { type: 'integer' },
          problem: { type: 'string' },
          failure_scenario: { type: 'string', description: 'concrete input or state and the wrong result' },
          fix: { type: 'string' },
        },
        required: ['severity', 'file', 'problem', 'fix'],
      },
    },
    brief_steps_missing: { type: 'array', items: { type: 'string' } },
  },
  required: ['package', 'verdict', 'findings', 'tests_rerun', 'brief_steps_missing'],
}

const FIX_SCHEMA = {
  type: 'object',
  properties: {
    package: { type: 'string' },
    head_sha: { type: 'string' },
    fixed: { type: 'array', items: { type: 'string' } },
    declined: { type: 'array', items: { type: 'string' }, description: 'finding and the reason it was not changed' },
    tests: { type: 'array', items: { type: 'object', properties: { command: { type: 'string' }, result_line: { type: 'string' } }, required: ['command', 'result_line'] } },
    clippy_clean: { type: 'boolean' },
    fmt_clean: { type: 'boolean' },
    still_open: { type: 'array', items: { type: 'string' } },
  },
  required: ['package', 'head_sha', 'fixed', 'declined', 'tests', 'clippy_clean', 'fmt_clean', 'still_open'],
}

function implPrompt(t, p, prev) {
  return `${common(t, p)}
YOU ARE THE AUTHOR of this package.
${prev ? `The package before yours in this lane (${prev}) is already committed on this branch; build on it.` : ''}

${p.resume
    ? `1. INTERRUPTED WORK IS IN THIS CHECKOUT. An earlier agent was cut off (the account's usage limit) while building this very package. Its uncommitted work is here: run git status --short and git diff (new files show as untracked: read them too). Its reasoning is lost and nothing it wrote was verified. Check that the branch is ${t.branch} and note git rev-parse HEAD (your base). After reading the brief (step 2), review that work critically against it: keep what is right and complete, fix or redo what is not, add what is missing. Treat it as a head start, not as a specification. You finish the package and you answer for all of it.`
    : `1. Check your start state: git status --short must show nothing, the branch must be ${t.branch}; note git rev-parse HEAD (your base). If the checkout is not clean or on another branch, stop and report status "blocked".`}
2. Read docs/plan/README.md fully (the working rules and the decisions of record), then the whole brief once, then your package's section closely, then the code it names. The brief was researched and fact-checked; its facts carry their sources. Where the real code makes the brief's design impossible, choose the smallest deviation that keeps its intent and record it.
3. Build exactly this package: the files, steps, tests and (for app packages) the scenario file and engine commands the brief lists for ${p.id}. Do not start other packages. Do not add a third-party crate; where the brief marks something "pending the user's OK", build the fallback it describes unless the brief says the decision is approved.
4. Quality bar: code a maintainer would accept. Errors are actionable messages, never raw dumps. A domain fact (a RAPID rule, an RWS endpoint, robot data, a provider API, a file format) is used only as the brief sources it; anything else is an "// ASSUMPTION:" comment and an entry in your notes. Tests must be able to fail and must assert the behaviour, not just run it.
5. Verify, and keep the real output: run the tests of every crate you changed; cargo clippy -p <each changed crate> --all-targets --offline --target x86_64-pc-windows-msvc -- -D warnings; cargo fmt --all --check. Save the full test output to ${SCRATCH}\\${WAVE}\\${p.id}-tests.txt (create the folder). All three must be clean before you commit.
6. Write the notes file docs/plan/notes/${p.id}.md. The integrator moves its content into the shared docs and DELETES the file, so no code comment, test comment or other file may point at docs/plan/notes/: a comment says what its reader needs in its own words and, for the full story, names "docs/decisions.md, package ${p.id}". (The notes file is committed with the package; the shared docs you must NOT edit are: docs/progress.md, CHANGELOG.md, docs/roadmap.md, CLAUDE.md, docs/milestones/*, docs/USER_GUIDE.md, docs/decisions.md, docs/completion-plan.md, README.md). Sections, in plain words for the project's readers:
   ## Changelog            (the user-visible change, a few lines; or "internal" with one line)
   ## User guide           (ready-to-paste text and the guide section it belongs to; or "nothing user-facing")
   ## Decisions and assumptions   (entries for docs/decisions.md with their sources; every // ASSUMPTION: you added)
   ## Progress             (done / stubbed (honest) / [UNVERIFIED] / how to run, quoting the real result lines)
   ## Boxes                (each acceptance box this package claims, quoted, with the test name that proves it; or "none")
   ## Roadmap rows         (the feature-to-scenario row(s) for docs/roadmap.md; or "none")
7. Commit: exactly ONE commit for this package: git add -A, then git commit -F <a message file you write in ${SCRATCH}\\${WAVE}\\>. Message: first line "M<milestone number>: <what>" (at most 72 characters, plain words; for release packages use the milestone the work belongs to, or M0 for tooling), a blank line, a short body, a blank line, then the trailer line
   ${p.model === 'fable' ? 'Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>' : 'Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>'}
   Check with git log -1 --format=%B and git status --short (must be clean).
8. Report with the structured result: status "done" only if everything in the brief's section is built, tests and lints are clean and the commit exists; "partial" if you had to leave a listed step out (say which under stubbed); "blocked" if you could not start. Quote real result lines; never claim a test you did not run.`
}

function reviewPrompt(t, p, impl) {
  return `${common(t, p)}
YOU ARE THE REVIEWER of this package. Another agent wrote it; you have not seen its reasoning and you should not trust its report. You do not change any file (no edits, no commits); you may run cargo test / clippy in this lane with the line above.

The commit under review: base ${impl.base_sha} .. head ${impl.head_sha} on ${t.branch}.
  git diff --stat ${impl.base_sha}..${impl.head_sha}
  git diff ${impl.base_sha}..${impl.head_sha} -- <path>
The author's claims (check them, do not rely on them): ${JSON.stringify({ summary: impl.summary, tests: impl.tests, stubbed: impl.stubbed, deviations: impl.deviations, boxes_claimed: impl.boxes_claimed || [] })}

Review against, in this order:
 1. THE BRIEF's section for ${p.id}: is every listed file, step, test, scenario and engine command there? List what is missing under brief_steps_missing.
 2. CORRECTNESS: read the changed code fully. Look for wrong results, missed cases, off-by-one and unit errors (millimetres, degrees, radians, seconds), numeric tolerance mistakes, panics on user-reachable paths (unwrap, expect, indexing, slicing, arithmetic overflow, division by zero), deadlocks and unbounded loops, state left half-changed on an error path, undo steps that do not restore, behaviour that differs between a station and an opened backup. Every finding needs a concrete failure scenario: the input or state and the wrong outcome.
 3. TESTS: re-run the package's tests yourself and record the real result lines. Would each new test fail if the code were wrong (try to name the mutation it would catch)? Are the assertions the brief asked for really made? Is anything asserted only by printing?
 4. FACTS: every domain fact in the code (RAPID semantics, RWS endpoints and payloads, robot data, provider APIs, file formats) must match what the brief sources, or be marked "// ASSUMPTION:" and listed in the notes file. An invented fact is a blocker.
 5. RULES in docs/plan/README.md ("Working rules for a package") and CLAUDE.md: engine command for every feature with its CmdKind; UI through the engine; i18n for UI strings; no new third-party crate; std threads only; public-repository rule (no personal or machine-specific text, no lane or scratch paths in files).
 6. THE NOTES FILE docs/plan/notes/${p.id}.md: present, complete, honest (what it calls done is done; stubs and [UNVERIFIED] items are named); the shared docs are untouched.
 7. clippy -D warnings and cargo fmt --all --check for the changed crates.
Severity: blocker = wrong results, data loss, a panic a user can reach, an invented fact, a claimed box that is not met, a broken build or test; major = a missed brief step, a test that cannot fail, a rule broken; minor = clarity, naming, small gaps. Do not pad the list: report only what you can defend with the code in front of you. verdict is "pass" only with no blocker and no major finding.`
}

function fixPrompt(t, p, impl, review) {
  return `${common(t, p)}
YOU FIX the review findings on this package. The package's commit is ${impl.head_sha} on ${t.branch} (base ${impl.base_sha}).

Findings from an independent reviewer: ${JSON.stringify(review.findings)}
Brief steps the reviewer found missing: ${JSON.stringify(review.brief_steps_missing)}

1. For each finding, look at the code and decide: it is right (fix it properly, with a test that would have caught it when it is a behaviour bug) or it is wrong (leave the code and say why under declined; a finding is not right just because it was reported). Fix every blocker and major finding that is right, and the minor ones that are cheap.
2. Add the missing brief steps unless they are impossible; what stays out is listed under still_open and in the notes file under "stubbed".
3. Re-run the tests of every crate you changed${t.kind === 'app' ? ' and the whole app test set (cargo test -p openstation-app)' : ''}, clippy -D warnings and cargo fmt --all --check. Save the output to ${SCRATCH}\\${WAVE}\\${p.id}-tests-after-fix.txt.
4. Update docs/plan/notes/${p.id}.md if what it says changed.
5. Keep ONE commit for the package: git add -A; git commit --amend --no-edit (amending your own package's commit is right here; never touch earlier commits). Check git status --short is clean and report the new head.
Report with the structured result; quote real result lines.`
}

phase('Implement')
log(`${WAVE}: ${TRACKS.length} lanes, ${TRACKS.reduce((n, t) => n + t.packages.length, 0)} packages`)

const results = await parallel(TRACKS.map(t => async () => {
  const out = []
  let prev = null
  for (const p of t.packages) {
    const effort = p.size === 'L' ? 'xhigh' : 'high'
    const coder = p.model === 'fable' ? 'fable' : 'opus'
    let impl = null
    if (p.built) {
      impl = p.built
    } else {
      try {
        impl = await agent(implPrompt(t, p, prev), { label: `build ${p.id} (${t.name}, ${coder})`, phase: 'Implement', model: coder, effort, schema: IMPL_SCHEMA })
      } catch (e) {
        impl = null
      }
    }
    if (!impl || impl.status === 'blocked' || !impl.head_sha || impl.head_sha === impl.base_sha) {
      out.push({ package: p.id, lane: t.name, state: 'not-built', impl })
      log(`${p.id}: not built; the rest of lane ${t.name} is skipped`)
      break
    }
    let review = p.review || null
    if (!review) {
      try {
        review = await agent(reviewPrompt(t, p, impl), { label: `review ${p.id}`, phase: 'Review', model: 'opus', effort: 'high', schema: REVIEW_SCHEMA })
      } catch (e) {
        review = null
      }
    }
    let fix = null
    let review2 = null
    const needsFix = review && (review.verdict === 'fix-needed' || (review.findings || []).length > 0 || (review.brief_steps_missing || []).length > 0)
    if (needsFix) {
      try {
        const resumeNote = p.fixResume ? `\n\nINTERRUPTED FIX WORK IS IN THIS CHECKOUT. An earlier agent was cut off (the account's usage limit) while fixing exactly these findings. Its uncommitted changes are here on top of the package's commit: run git status --short and git diff and read them all first (new files show as untracked: read them too). Its reasoning is lost and NOTHING it wrote was built or tested. Keep what is right, complete what is missing, correct what is wrong, and verify everything as step 3 says before you amend the commit. Say in your report, finding by finding, what the interrupted work had done and what you changed.`  : ''
        fix = await agent(fixPrompt(t, p, impl, review) + resumeNote, { label: `fix ${p.id}`, phase: 'Fix', model: coder, effort: p.size === 'L' ? 'xhigh' : 'high', schema: FIX_SCHEMA })
      } catch (e) {
        fix = null
      }
      const hadBlocker = (review.findings || []).some(f => f.severity === 'blocker' || (p.rereviewMajors && f.severity === 'major'))
      if (fix && hadBlocker) {
        const impl2 = { ...impl, head_sha: fix.head_sha || impl.head_sha }
        try {
          review2 = await agent(reviewPrompt(t, p, impl2) + `\n\nThis is the SECOND review, after fixes for these blockers: ${JSON.stringify((review.findings || []).filter(f => f.severity === 'blocker').map(f => f.problem))}. Check first that each is really fixed, then look for anything the fixes broke.`,
            { label: `re-review ${p.id}`, phase: 'Review', model: 'opus', effort: 'high', schema: REVIEW_SCHEMA })
        } catch (e) {
          review2 = null
        }
      }
    }
    const last = review2 || review
    const openBlockers = review2 ? (review2.findings || []).filter(f => f.severity === 'blocker' || f.severity === 'major') : []
    out.push({
      package: p.id,
      lane: t.name,
      state: !review ? 'built-unreviewed' : (needsFix && !fix ? 'review-findings-unfixed' : (openBlockers.length ? 'open-findings-after-fix' : 'ready')),
      status: impl.status,
      base_sha: impl.base_sha,
      head_sha: (fix && fix.head_sha) || impl.head_sha,
      subject: impl.commit_subject,
      summary: impl.summary,
      lines_added: impl.lines_added,
      tests: (fix && fix.tests && fix.tests.length ? fix.tests : impl.tests),
      boxes_claimed: impl.boxes_claimed || [],
      stubbed: impl.stubbed,
      unverified: impl.unverified,
      deviations: impl.deviations,
      public_api_changes: impl.public_api_changes || [],
      review: review ? { verdict: review.verdict, blockers: (review.findings || []).filter(f => f.severity === 'blocker').length, majors: (review.findings || []).filter(f => f.severity === 'major').length, minors: (review.findings || []).filter(f => f.severity === 'minor').length, missing: review.brief_steps_missing } : null,
      fix: fix ? { fixed: fix.fixed.length, declined: fix.declined, still_open: fix.still_open } : null,
      open_after_fix: openBlockers.map(f => ({ severity: f.severity, file: f.file, problem: f.problem })),
    })
    if (impl.status !== 'done' && p !== t.packages[t.packages.length - 1]) {
      log(`${p.id}: ${impl.status}; lane ${t.name} goes on only if the next package does not need the missing part`)
    }
    prev = p.id
  }
  return { lane: t.name, branch: t.branch, packages: out }
}))

return { wave: WAVE, lanes: results.map((r, i) => r || { lane: TRACKS[i].name, branch: TRACKS[i].branch, packages: [], failed: true }) }
