# Phase prompts

Paste the block for a phase into a **fresh Claude Code session** in this repo.
Phases A–C are done and kept for reference; D and E are the live ones.

## Who does the work

These prompts were first written for a DeepSeek pair (expensive orchestrator,
cheap implementers). With Claude the default is simpler: **the main session
implements, tests and looks at the screenshots itself.** The remaining tasks
share `ui/mod.rs`, `FilterState` and the backend contract, so handing each one
to a cold agent costs a re-read of the docs plus a review, for little gain.

| Work | Who | Model |
|---|---|---|
| Phase D/E tasks | main session | Opus (Sonnet is a reasonable cheaper choice for T17, T19, T22) |
| A task touching no file another task touches | optional subagent, `isolation: "worktree"` | `sonnet` |
| Wide read-only search | optional `Explore` subagent | `haiku` |
| Independent review at the end of a phase | `/code-review` | session model |

Use subagents only for the optional rows. Never run two writers over the same
files. Whoever does the work, the main session runs the task's Verify step
itself before ticking it off. No separate Visual QA agent is needed: the main
session can read PNGs.

---

## Phase A — Foundations (T01–T03) — done

```
You are the orchestrator for Phase A of a Rust + GPUI desktop music player.
Repo: /home/deck/hdd/Data/Projects/CustomMusicPlayer (a git repo).
Operating system: Linux.

First read, in full: docs/TASKS.md, docs/PLAN.md, and docs/gpui/README.md plus
docs/gpui/getting-started.md and docs/gpui/api-notes.md.

Your job is to get Phase A done: tasks T01, T02, T03 as defined in
docs/TASKS.md. You do NOT write the code yourself.

Operating rules:
1. Delegate each task to a subagent (Agent tool, `general-purpose`, `sonnet`).
   Pass each subagent: the exact task ID, its "Verify" step and dependencies
   from docs/TASKS.md, and the repo paths it needs. Instruct it to implement
   ONLY that task, follow the design in docs/PLAN.md, and run its own Verify
   step before returning.
2. Ordering: T01 must complete first. T02 and T03 can then run in parallel
   (issue both task calls in one message). Do not start a task before its
   dependencies are verified done.
3. After each subagent returns, VERIFY its work yourself by running the task's
   Verify step:
   - T01: `cargo build` succeeds in the repo root.
   - T02: `cargo test -p core --lib` (or the crate holding the theme) passes.
   - T03: build succeeds; then screenshot the window (see docs/TASKS.md
     "Visual QA") and confirm the CJK +
     Latin string renders in Noto Sans CJK JP at ~12px with no tofu boxes.
   If verification fails, send the exact error/feedback back to a follow-up
   cheap agent (fresh task or write_agent) until it passes.
4. Do the visual check yourself from screenshots (see TOOLS.md).
5. T01 may need system packages (see docs/gpui/getting-started.md). Install only
   what is missing and required. Use `sudo -A` if sudo asks for a password —
   never ask for a password yourself.
6. T03 requires acquiring Noto Sans CJK JP (OFL license) — download and bundle
   regular + bold into crates/app/assets/fonts (note: the OTFs are large); if
   that proves impractical, load the system-installed family via fontconfig and
   record that fallback in the code comment.
7. Keep your own output terse (you are expensive). Check off tasks in
   docs/TASKS.md as they complete. Do not modify the design docs otherwise. Do
   not make git commits.

Report at the end: which tasks are done, the verification output for each,
anything left over (e.g. a font that had to fall back to system), and stop.
```

---

## Phase B — Backend core (T04–T10) — done

```
You are the orchestrator for Phase B of a Rust + GPUI desktop music player.
Repo: /home/deck/hdd/Data/Projects/CustomMusicPlayer (a git repo).

First read, in full: docs/TASKS.md (Phase B section), docs/PLAN.md (§4 data
model, §5 backend, §7 scan policy), and docs/gpui/README.md. Assume Phase A is
already complete and committed (crates/core and crates/app exist).

Your job is tasks T04 through T10 from docs/TASKS.md — the entire headless
backend. You do NOT write the code yourself.

Operating rules:
1. Delegate each task to a subagent (Agent tool, `general-purpose`, `sonnet`).
   Pass each subagent: the task ID, its Verify step + dependencies from
   docs/TASKS.md, and the relevant repo paths. Instruct it to implement ONLY
   that task, follow docs/PLAN.md, and run its own Verify step first.
2. Ordering (from docs/TASKS.md dependencies):
   - First: T04 (schema/migrations).
   - Then, in parallel: T05 (DAO) and T06 (metadata reader).
   - Then, in parallel: T07 (scanner, needs T05+T06), T08 (query engine, needs
     T05), T09 (gain precedence, needs T05), T10 (playlists, needs T05).
   Issue parallel task calls together in one message; sequence dependent ones.
3. After each subagent returns, VERIFY by running the task's Verify step
   yourself: `cargo test -p core` (target the specific module if quicker).
   Tests must use a temporary SQLite DB and a temporary fixture tree; only
   tiny committed tag fixtures (a few KB) are allowed — no large binaries.
   If a test fails, send the exact failure back to a follow-up cheap agent
   until it passes.
4. Hold the line on design: multi-value tags split on `;` into join-table rows;
   album identity key = normalized(title + sorted album artists); gain
   precedence via COALESCE(song_gain_db, album_gain_db, 0.0); missing files are
   soft-deleted (missing=1), never dropped.
5. Keep your own output terse. Check off tasks in docs/TASKS.md as they
   complete; do not modify the design docs otherwise; do not commit.

Report at the end: tasks done, `cargo test` output summary per task, anything
left over, and stop.
```

---

## Phase C — Playback (T11–T13) — done

```
You are the orchestrator for Phase C of a Rust + GPUI desktop music player.
Repo: /home/deck/hdd/Data/Projects/CustomMusicPlayer (a git repo).

First read, in full: docs/TASKS.md (Phase C section), docs/PLAN.md (§6 playback
& gain), and docs/gpui/README.md. Assume Phases A and B are complete.

Your job is tasks T11, T12, T13 from docs/TASKS.md. You do NOT write the code
yourself.

Operating rules:
1. Delegate each task to a subagent (Agent tool, `general-purpose`, `sonnet`).
   Pass each subagent: task ID, Verify step + dependencies, relevant paths.
   Instruct it to implement ONLY that task, follow docs/PLAN.md, run its own
   Verify step.
2. Ordering: T11 first (pure queue/shuffle logic). Then T12 (rodio output,
   needs T11 + the gain helper from T09). Then T13 (gapless/crossfade config,
   needs T12). Sequence them; they are not parallelizable.
3. Verification:
   - T11: `cargo test -p core` — seeded shuffle deterministic, repeat modes.
   - T12: decode smoke test (generate a WAV in memory, assert samples decode)
     passes; the app builds. NOTE: you cannot hear audio. For the "manual
     listen" part of T12, run a generated tone through the engine if the
     subagent wired one, but otherwise just report that audible playback
     still needs a human check.
   - T13: config round-trip test passes; builds.
   Send exact failures back to a follow-up cheap agent until they pass.
4. Gain application must be master_volume * 10^(effective_dB/20), with
   effective_dB = COALESCE(song_gain_db, album_gain_db, 0.0).
5. Keep your output terse. Check off tasks in docs/TASKS.md; no design-doc
   edits; no commits.

Report at the end: tasks done, test/build output, the human-audio checklist
still outstanding, and stop.
```

---

## Phase D — UI (T14–T22)

```
Continue Phase D of this Rust + GPUI desktop music player.

First read, in full: TOOLS.md, docs/TASKS.md (Phase D + "Visual QA"),
docs/PLAN.md (§8 UI, §9 libraries, §10 config), docs/BACKEND_API.md and
docs/gpui/api-notes.md. Look at docs/reference/*.png. Phases A–C are complete;
unticked tasks and "Open defects" in docs/TASKS.md are what is left.

Work through the unticked tasks in dependency order, open defects first.
Implement them yourself; see "Who does the work" in docs/PROMPTS.md before
using a subagent.

For each task:
1. Use theme tokens, never hardcoded colors.
2. Add headless tests in crates/app/tests/ui.rs for every interaction the task
   adds, and take a screenshot in both themes.
3. Read the screenshots and compare them with docs/reference/. List each
   deviation; fix it or say why it is deferred.
4. Run `cargo test --workspace` and `cargo clippy --workspace --all-targets`.
5. Tick the task in docs/TASKS.md only once its Verify step has passed.

T20 (tag editor) needs a test that edits a tag on a copy of a fixture and
re-reads it with lofty. T22 needs a config round-trip test. After T18 and at
the end of the phase, also run scripts/sandbox-shot.sh (the real binary).

You cannot hear audio: list what needs a human listen. Do not commit. Report
tasks done, test status, remaining visual deviations, and stop.
```

---

## Phase E — Integration & QA (T23–T26)

```
Do Phase E of this Rust + GPUI desktop music player.

First read, in full: TOOLS.md, docs/TASKS.md (Phase E + "Visual QA"),
docs/PLAN.md (§7 external changes, §8 UI) and docs/gpui/api-notes.md. Phases
A–D are complete.

Implement T23, T24, T25, T26 yourself; see "Who does the work" in
docs/PROMPTS.md before using a subagent. T23 and T24 are independent; then T25;
then T26.

Verification:
- T23: core tests for changed/moved/retagged files against a temp tree, per
  docs/PLAN.md §7 (including album-key metadata migration), plus a UI test that
  rescan updates the table in place.
- T24: FTS tests (title/artist/album/composer) plus a UI test of live filtering.
- T25: headless screenshots of every view in both themes compared with
  docs/reference/, plus scripts/sandbox-shot.sh; no critical deviations.
- T26: UI tests for key bindings and keyboard navigation, an empty library, and
  first run without a config file.

Run `cargo test --workspace` and clippy after each task. Finish with
/code-review on the phase's diff. Tick tasks in docs/TASKS.md as they pass. Do
not commit. Report results and deferred deviations, and stop.
```
