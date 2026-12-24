export const meta = {
  name: 'openstation-docs-round',
  description: 'Move the notes of finished OpenStation packages into the shared docs in a docs lane; two agents check the commit against the notes and the rules; the findings are fixed in the same commit',
  phases: [
    { title: 'Write', detail: 'one agent moves the notes into the shared docs and commits', model: 'opus' },
    { title: 'Check', detail: 'two agents compare the commit with the notes: nothing lost, nothing claimed without proof', model: 'opus' },
    { title: 'Fix', detail: 'the findings are fixed in the same commit', model: 'opus' },
  ],
}

const A = args || {}
const LANE = A.lane
const MAIN = A.main
const BRANCH = A.branch
const TODAY = A.today
const SCRATCH = A.scratch
const ROUND = A.round
const IDS = A.ids || []
const FACTS = A.facts || []
const SUBJECT = A.subject
const TOKENS = A.tokens || []

const COMMON = `
You work on the documentation of OpenStation, a Rust robot programming and simulation workbench (ABB RAPID first). CLAUDE.md is loaded for you; its rules on test honesty and invented facts apply to documentation as much as to code. Today is ${TODAY}.

YOUR CHECKOUT: ${LANE}   (branch ${BRANCH})
It is the ONLY place you may read project files from or change files in. The folder you were started in (${MAIN}) is the main checkout and is OFF LIMITS: never edit or run git there. Every git command is written as: git -C '${LANE}' ...   No cargo build is needed or wanted (this is a documentation job; other agents are compiling on this PC). You may run: git, and python -I scripts\\plan_tool.py from inside the checkout. Never push. Never change git configuration. Do not spawn subagents.
Files are UTF-8 without BOM with LF line endings. Change them only with the Read / Edit / Write tools using absolute paths under ${LANE} (never through shell redirection, Set-Content or Out-File). Large files (docs/decisions.md has about 3,900 lines, docs/progress.md and docs/USER_GUIDE.md are long, CLAUDE.md's status is one very long line): read the parts you need with offset and limit or with Grep; never rewrite a whole large file.

PUBLIC REPOSITORY: every line you write is world-readable. Nothing personal or machine-specific may enter any file: no user names, no absolute paths with a user folder (your checkout path and the scratch path must never appear in a file), no host names, no e-mail addresses, nothing about the owner or the owner's robot cell beyond what the docs already say, and no quotations of what the owner wrote in chat (say "the user decided ..." in your own words). Never open RobotStudioExampleFiles/ anywhere.

THE ROUND: ${ROUND}. These ${IDS.length} work packages were built in separate lanes, each reviewed by a second agent and fixed, then brought onto main: ${IDS.join(', ')}.
Each has a notes file docs/plan/notes/<id>.md written by its author for exactly this job, with the sections: Changelog / User guide / Decisions and assumptions / Progress / Boxes / Roadmap rows. The plan they belong to: docs/completion-plan.md, docs/plan/README.md (working rules, decisions of record D1..., lead notes L1...), docs/plan/packages.tsv.

FACTS FROM THE LEAD (settled at integration; use them as given):
${FACTS.map((f, i) => `  F${i + 1}. ${f}`).join('\n')}

PLACEHOLDERS: the lead's integration results are not known yet. Where the docs need them, write the token itself, exactly, and the lead replaces it with the real output before the commit reaches main:
${TOKENS.map(t => `  ${t.token}  =  ${t.meaning}`).join('\n')}
Never invent a number or a result line for these. Result lines that a notes file quotes from its own lane run may be quoted as "run in the package's lane".
`

const WRITE_SCHEMA = {
  type: 'object',
  properties: {
    base_sha: { type: 'string' },
    head_sha: { type: 'string' },
    files_changed: { type: 'array', items: { type: 'string' } },
    notes_removed: { type: 'array', items: { type: 'string' } },
    boxes_ticked: { type: 'array', items: { type: 'object', properties: { file: { type: 'string' }, box: { type: 'string' }, package: { type: 'string' }, proving_test: { type: 'string' }, test_found_at: { type: 'string' } }, required: ['file', 'box', 'package', 'proving_test', 'test_found_at'] } },
    boxes_left_open: { type: 'array', items: { type: 'string' }, description: 'claimed or half-claimed boxes that stay open, each with the reason' },
    open_boxes_per_milestone: { type: 'string', description: 'the recount, e.g. "M0 2, M1 2, ..." and the total' },
    adrs_added: { type: 'array', items: { type: 'string' } },
    for_the_lead: { type: 'array', items: { type: 'string' }, description: 'points in the notes that need the lead or the user to decide, and anything in the notes that contradicts another note, a brief or the lead facts' },
    placeholders_used: { type: 'array', items: { type: 'string' }, description: 'file and token, one per place' },
  },
  required: ['base_sha', 'head_sha', 'files_changed', 'notes_removed', 'boxes_ticked', 'boxes_left_open', 'open_boxes_per_milestone', 'for_the_lead', 'placeholders_used'],
}

const CHECK_SCHEMA = {
  type: 'object',
  properties: {
    verdict: { type: 'string', enum: ['pass', 'fix-needed'] },
    findings: {
      type: 'array',
      items: {
        type: 'object',
        properties: {
          severity: { type: 'string', enum: ['blocker', 'major', 'minor'] },
          file: { type: 'string' },
          where: { type: 'string', description: 'heading or a few words that locate it' },
          problem: { type: 'string' },
          source: { type: 'string', description: 'the notes file and section, the lead fact, or the rule it breaks' },
          fix: { type: 'string' },
        },
        required: ['severity', 'file', 'problem', 'fix'],
      },
    },
    checked: { type: 'array', items: { type: 'string' }, description: 'what you compared, one line each, so the lead sees the coverage' },
  },
  required: ['verdict', 'findings', 'checked'],
}

const FIX_SCHEMA = {
  type: 'object',
  properties: {
    head_sha: { type: 'string' },
    fixed: { type: 'array', items: { type: 'string' } },
    declined: { type: 'array', items: { type: 'string' }, description: 'finding and why it was not changed' },
    still_open: { type: 'array', items: { type: 'string' } },
  },
  required: ['head_sha', 'fixed', 'declined', 'still_open'],
}

const writePrompt = `${COMMON}
YOU ARE THE INTEGRATOR. Move the content of the ${IDS.length} notes files into the shared docs so that a reader of the docs needs no notes file, then remove those notes files. One commit.

Start: git -C '${LANE}' status --short must print nothing and the branch must be ${BRANCH}; note git rev-parse HEAD (your base). Read docs/plan/README.md ("Working rules for a package" and the lead notes), then every one of the ${IDS.length} notes files fully, before you write anything. Look at how the previous round was written up and follow its form: in docs/decisions.md the entry "Wave 1 of the completion plan", in docs/progress.md the newest entries at the top of the Log, in CHANGELOG.md the top section, in CLAUDE.md the first block of the status line.

What goes where:
 1. CHANGELOG.md: the user-visible changes from each note's Changelog section, in the file's own style and grouping, in the section for unreleased work; what a note calls "internal" goes in as a short line under the internal or developer group the file already uses.
 2. docs/USER_GUIDE.md: each note's User guide text, in the guide section the note names (or the closest one that exists), written for the end user in the guide's voice. Developer notes do not belong there. "nothing user-facing" means no edit.
 3. docs/decisions.md (an append-only log: add at the end, never edit or re-order what is there): one dated entry for this round, formed like the wave 1 entry, with every decision and every assumption of every note under its package id, each with the sources the note gives. A note that carries a full ADR text for a new crate (fuzzkit, controller-api) gets that text as its own ADR entry, numbered after the last ADR in the file. The lead's decisions listed in the facts go in as well, as the lead's.
 4. docs/architecture.md: the crate-map rows the notes give for new crates, and the test-only edge of lead note L20.
 5. docs/progress.md: one new session entry at the top of the Log, in the file's format (done / stubbed / [UNVERIFIED] / next / how to run what exists). Everything a note marks stubbed or [UNVERIFIED] stays so, in the note's sense, package by package; do not drop or soften any of it. Totals and launcher results come from the placeholders.
 6. docs/roadmap.md: the rows from each note's "Roadmap rows", and the status wording the file keeps per milestone.
 7. docs/milestones/*.md: tick an acceptance box ONLY when a note's Boxes section claims it in full AND names the test that proves it AND you find that test in the code with Grep (record where). A box a note claims in part, or "pending" another package, stays open; say what is left in the way that file already records such remarks. Most of these packages claim no box: that is expected.
 8. docs/plan/packages.tsv: the status column becomes "done" for exactly these ids; nothing else in the file changes (tabs stay tabs). Then run, inside the checkout: python -I scripts\\plan_tool.py ready docs\\plan\\packages.tsv   and keep its output for your report.
 9. docs/completion-plan.md: the section "Where we stand": packages done, the open acceptance boxes per milestone recounted from the milestone files after your ticks, and one or two lines on this round. Use the placeholder for the test total.
10. CLAUDE.md: ONLY the "Current status" line near the end. Put one new block at the very front of that line (inside the bold), in the style of the "WAVE 1 OF THE COMPLETION PLAN" block: what this round added in at most 90 words, the placeholder test total, what is open, and "NEXT:" with the ready packages. The rest of the line and of the file stays byte for byte. It remains one line.
11. Remove the notes files of these ids, and only these: git -C '${LANE}' rm -q docs/plan/notes/<id>.md
12. Any other doc only if a note names it (for example docs/quality.md, docs/testing.md, docs/references.md).

Writing rules: plain words, short sentences, the docs' British spelling ("licence"). Say what was built, not how the work was organised (no lane names, no agent talk, no "reviewer found"). Keep each fact with its source. Where two notes disagree, or a note disagrees with a lead fact, the lead fact wins and you list the disagreement under for_the_lead.

Before you commit: read your whole diff once (git -C '${LANE}' diff and git status --short) and check that nothing personal or machine-specific is in an added line (search the added lines for "Users", "AppData", "scratch", "lanes", "@" addresses), that docs/decisions.md and docs/progress.md only gained lines, and that CLAUDE.md changed in one line only.
Commit: git -C '${LANE}' add -A; then commit with -F <a message file you write under ${SCRATCH}\\docs-round\\ (create the folder)>. Message: first line exactly "${SUBJECT}", a blank line, a body of a few lines, a blank line, then the trailer line
   Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
Check with git log -1 --format=%B and git status --short (must be clean). Report with the structured result.`

function checkPrompt(w, lens) {
  const head = `${COMMON}
YOU ARE A CHECKER of the documentation commit another agent made. You change no file and make no commit. Do not trust its report; read the commit.
The commit: base ${w.base_sha} .. head ${w.head_sha} on ${BRANCH}.
  git -C '${LANE}' diff --stat ${w.base_sha}..${w.head_sha}
  git -C '${LANE}' diff ${w.base_sha}..${w.head_sha} -- <path>
The notes files as they were before the commit removed them:  git -C '${LANE}' show ${w.base_sha}:docs/plan/notes/<id>.md
The author's own summary (check it, do not rely on it): ${JSON.stringify({ boxes_ticked: w.boxes_ticked, boxes_left_open: w.boxes_left_open, adrs_added: w.adrs_added || [], open_boxes_per_milestone: w.open_boxes_per_milestone })}
`
  if (lens === 'content') {
    return `${head}
YOUR LENS: NOTHING LOST, NOTHING ADDED.
For each of the ${IDS.length} packages, read its notes file fully and find each item in the diff:
 - every Changelog line (in CHANGELOG.md);
 - the User guide text (in docs/USER_GUIDE.md, in a fitting section, in the end user's voice, with the same meaning: same command names, same keys, same limits);
 - every decision and every assumption with its source (in docs/decisions.md), and the ADR texts for new crates;
 - every Progress item: done, stubbed, [UNVERIFIED] (in docs/progress.md), none dropped and none softened ("[UNVERIFIED]" turned into plain text, "stubbed" turned into "done", "pending" left out);
 - every Roadmap row (in docs/roadmap.md); crate-map rows (docs/architecture.md).
Then the other way round: for each added paragraph in the diff, is there a source in a notes file or in the lead's facts? A statement about RAPID, RobotWare, RWS, a provider API or a file format that no note carries is an invented fact (blocker). A command name, option or key that differs from the note is a major finding.
Also: do the lead's facts appear as given (the lead's decisions recorded as the lead's)?
Report each finding with the notes file and section it comes from. Do not pad: only what you can show.`
  }
  return `${head}
YOUR LENS: HONESTY, BOOKKEEPING AND FORM.
 1. Boxes: for every acceptance box the commit ticks in docs/milestones/*.md (compare the "- [ ]" and "- [x]" lines in the diff), the notes file must claim it in full and name the proving test, and that test must exist in the code: find it with Grep under crates/ and name the file. A ticked box without all three is a blocker. A box whose note says "in part" or "pending" must still be open.
 2. Numbers: no test total, launcher result or CI result may be stated except through the placeholders (${TOKENS.map(t => t.token).join(', ')}) or as a line quoted from a notes file and marked as run in the package's lane. Any other "N tests pass" style claim for this round is a blocker. The open-box recount in docs/completion-plan.md must equal what the milestone files show after the commit: count the "- [ ]" acceptance boxes yourself.
 3. docs/plan/packages.tsv: exactly these ids changed to "done" and nothing else (read the diff of the file; tabs kept): ${IDS.join(', ')}.
 4. Notes files: exactly these ${IDS.length} removed; any other notes file untouched.
 5. Logs: docs/decisions.md and docs/progress.md only gained lines (git diff --numstat shows the deletions; a deleted or changed old line is a major finding unless it is a status marker the file's own format updates). The new decisions entry sits at the end; the new progress entry at the top of the Log.
 6. CLAUDE.md: one changed line, the status line; it is still a single line; the new block is at the front; the old text after it is unchanged (compare the tail of the old and new line).
 7. Public repository rule: search the added lines for personal or machine-specific text (a user folder path, "AppData", a scratch or lane path, a host name, an e-mail address other than the two noreply addresses the project already uses, a quotation of the owner's chat words). Any hit is a blocker.
 8. Form: Markdown that renders (tables with the right number of cells, closed code fences, links that point at files that exist after the commit: a link to a removed notes file is a major finding); no leftover text that talks about lanes, agents or reviewers; UTF-8 without mojibake (search the added lines for the characters "Ã", "â€").
Report only what you can show, each with where it is.`
}

function fixPrompt(w, findings) {
  return `${COMMON}
YOU FIX the findings two independent checkers made on the documentation commit ${w.head_sha} on ${BRANCH} (base ${w.base_sha}). The notes files as they were: git -C '${LANE}' show ${w.base_sha}:docs/plan/notes/<id>.md

Findings: ${JSON.stringify(findings)}

For each finding, look at the docs and the notes and decide: it is right (fix it) or it is wrong (leave the text and say why under declined; a finding is not right just because it was reported). Fix every blocker and major finding that is right and the cheap minor ones. Keep to the writing rules: plain words, each fact with its source, placeholders stay placeholders, the logs only gain lines, CLAUDE.md changes in its status line only.
Then keep ONE commit: git -C '${LANE}' add -A; git -C '${LANE}' commit --amend --no-edit. Check git status --short is clean and report the new head.`
}

phase('Write')
const w = await agent(writePrompt, { label: `docs: ${ROUND}`, phase: 'Write', model: 'opus', effort: 'high', schema: WRITE_SCHEMA })
if (!w || !w.head_sha || w.head_sha === w.base_sha) {
  return { state: 'not-written', write: w }
}

phase('Check')
const checks = (await parallel(['content', 'form'].map(lens => () =>
  agent(checkPrompt(w, lens), { label: `check docs: ${lens}`, phase: 'Check', model: 'opus', effort: 'high', schema: CHECK_SCHEMA })
    .then(r => r && { lens, ...r })))).filter(Boolean)
const findings = checks.flatMap(c => (c.findings || []).map(f => ({ lens: c.lens, ...f })))
log(`checks: ${checks.length} of 2 reported, ${findings.length} findings (${findings.filter(f => f.severity === 'blocker').length} blockers, ${findings.filter(f => f.severity === 'major').length} majors)`)

let fix = null
if (findings.length) {
  phase('Fix')
  try {
    fix = await agent(fixPrompt(w, findings), { label: 'fix docs', phase: 'Fix', model: 'opus', effort: 'high', schema: FIX_SCHEMA })
  } catch (e) {
    fix = null
  }
}

return {
  state: checks.length < 2 ? 'checks-incomplete' : (findings.length && !fix ? 'findings-unfixed' : 'ready'),
  base_sha: w.base_sha,
  head_sha: (fix && fix.head_sha) || w.head_sha,
  write: w,
  checks: checks.map(c => ({ lens: c.lens, verdict: c.verdict, checked: c.checked, findings: c.findings })),
  fix,
}
