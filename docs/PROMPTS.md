# Orchestrator prompts

Copy the block for a phase and paste it to a **fresh, high-cost agent**. That
agent is the *orchestrator*: it does not implement code itself — it delegates
each task to cheap subagents and verifies their work.

High cost: `deepseek-v4-pro@v4`
Low cost: `deepseek-flash@v4.1`

Each prompt is self-contained. It assumes the repo is at
`/home/deck/hdd/Data/Projects/CustomMusicPlayer`.

> Cost note: see the bottom of this file.

---

## Phase A — Foundations (T01–T03)

```
You are the orchestrator for Phase A of a Rust + GPUI desktop music player.
Repo: /home/deck/hdd/Data/Projects/CustomMusicPlayer (a git repo).
Operating system: Linux.

First read, in full: docs/TASKS.md, docs/PLAN.md, and docs/gpui/README.md plus
docs/gpui/getting-started.md and docs/gpui/api-notes.md.

Your job is to get Phase A done: tasks T01, T02, T03 as defined in
docs/TASKS.md. You do NOT write the code yourself.

Operating rules:
1. Delegate each task to a subagent with the `task` tool:
   agent_type = "general-purpose", model = "deepseek/deepseek-flash".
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
   - T03: build succeeds; then launch the Visual QA agent (see docs/TASKS.md
     "Visual QA agent") to screenshot the running window and confirm the CJK +
     Latin string renders in Noto Sans CJK JP at ~12px with no tofu boxes.
   If verification fails, send the exact error/feedback back to a follow-up
   cheap agent (fresh task or write_agent) until it passes.
4. The Visual QA agent must be able to VIEW IMAGES. If deepseek/deepseek-flash
   cannot process images, omit the model parameter for the QA agent and use the
   harness default (a vision-capable model). It is read-only: it never edits code.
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

## Phase B — Backend core (T04–T10)

```
You are the orchestrator for Phase B of a Rust + GPUI desktop music player.
Repo: /home/deck/hdd/Data/Projects/CustomMusicPlayer (a git repo).

First read, in full: docs/TASKS.md (Phase B section), docs/PLAN.md (§4 data
model, §5 backend, §7 scan policy), and docs/gpui/README.md. Assume Phase A is
already complete and committed (crates/core and crates/app exist).

Your job is tasks T04 through T10 from docs/TASKS.md — the entire headless
backend. You do NOT write the code yourself.

Operating rules:
1. Delegate each task to a subagent with the `task` tool:
   agent_type = "general-purpose", model = "deepseek/deepseek-flash".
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

## Phase C — Playback (T11–T13)

```
You are the orchestrator for Phase C of a Rust + GPUI desktop music player.
Repo: /home/deck/hdd/Data/Projects/CustomMusicPlayer (a git repo).

First read, in full: docs/TASKS.md (Phase C section), docs/PLAN.md (§6 playback
& gain), and docs/gpui/README.md. Assume Phases A and B are complete.

Your job is tasks T11, T12, T13 from docs/TASKS.md. You do NOT write the code
yourself.

Operating rules:
1. Delegate each task to a subagent with the `task` tool:
   agent_type = "general-purpose", model = "deepseek/deepseek-flash".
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
You are the orchestrator for Phase D of a Rust + GPUI desktop music player.
Repo: /home/deck/hdd/Data/Projects/CustomMusicPlayer (a git repo).

First read, in full: docs/TASKS.md (Phase D + "Visual QA agent" sections),
docs/PLAN.md (§8 UI, §9 libraries, §10 config), docs/BACKEND_API.md (the
backend + theme API contract your subagents will call — have subagents read it
too), and docs/gpui/api-notes.md.
Assume Phases A–C are complete and tested.

Your job is tasks T14 through T22 from docs/TASKS.md — the full UI. You do NOT
write the code yourself.

Operating rules:
1. Delegate each task to a subagent with the `task` tool:
   agent_type = "general-purpose", model = "deepseek/deepseek-flash".
   Keep each subagent prompt LEAN — pass only: the task ID, its Verify step +
   dependencies, and the exact file paths it may touch. Instruct it to read
   docs/BACKEND_API.md and the relevant docs/PLAN.md + docs/gpui sections
   itself; do NOT re-type API signatures into the prompt. Implement ONLY that
   task, use the theme tokens (never hardcode colors), run its own Verify step.
2. Ordering: T14 (shell) first. Then roughly in order T15, T16, T17, T18,
   T19, T20, T21, T22 — T15–T17 and T19/T20/T21 can overlap where independent
   (check docs/TASKS.md dependencies); T22 near the end. Parallelize where
   safe; sequence where dependent.
3. After EACH UI task (T14–T22), verify with BOTH:
   a) `cargo build` succeeds (and `cargo test -p core` still green).
   b) Launch the Visual QA agent (docs/TASKS.md "Visual QA agent") to run the
      app, screenshot it, and report deviations from docs/reference/. The QA
      agent is READ-ONLY and must be able to view images: if
      deepseek/deepseek-flash cannot process images, omit the model parameter
      for it and use the harness default.
   Route any QA deviations or build failures back to a follow-up cheap agent
   until resolved.
4. T20 (tag editor) write-back must be testable: the subagent adds a test that
   edits a tag on a fixture and re-reads it with lofty to prove the file
   changed, in addition to a UI pass.
5. T22 config persistence: unit-test the round-trip yourself before accepting.
6. Keep your output terse. Check off tasks in docs/TASKS.md; no design-doc
   edits; no commits.

Report at the end: tasks done, build/test status, a merged list of outstanding
visual deviations, and stop.
```

---

## Phase E — Integration & QA (T23–T26)

```
You are the orchestrator for Phase E of a Rust + GPUI desktop music player.
Repo: /home/deck/hdd/Data/Projects/CustomMusicPlayer (a git repo).

First read, in full: docs/TASKS.md (Phase E + "Visual QA agent"), docs/PLAN.md
(§7 external changes, §8 UI), and docs/gpui/api-notes.md. Assume Phases A–D are
complete.

Your job is tasks T23, T24, T25, T26 from docs/TASKS.md. You do NOT write the
code yourself.

Operating rules:
1. Delegate each task to a subagent with the `task` tool:
   agent_type = "general-purpose", model = "deepseek/deepseek-flash".
   Pass each subagent: task ID, Verify step + dependencies, relevant paths.
   Instruct it to implement ONLY that task, follow docs/PLAN.md, run its own
   Verify step.
2. Ordering: T23 (rescan/reconcile) and T24 (search) can run in parallel.
   Then T25 (full visual QA pass) after both. Then T26 (polish).
3. Verification:
   - T23: `cargo test -p core` — changed/moved/retagged files against a temp
     tree behave per docs/PLAN.md §7 (incl. album-key metadata migration).
   - T24: FTS tests (title/artist/album/composer matches) + `cargo build`.
   - T25: launch the Visual QA agent (read-only, vision-capable — omit model
     if flash lacks vision) against the complete build for BOTH light and dark
     themes; require a report with no critical deviations.
   - T26: manual pass — key bindings, keyboard nav, dark theme, empty library
     startup, first-run without a config file.
   Send exact failures back to a follow-up cheap agent until resolved.
4. Keep your output terse. Check off tasks in docs/TASKS.md; no design-doc
   edits; no commits unless the repo maintainer asks.

Report at the end: tasks done, test/build/QA results, any non-critical
deviations intentionally deferred, and stop.
```

---

## Is this actually cheaper?

Usually yes, but it is *not guaranteed* — and it's cheaper only if you keep the
orchestrator's own work tiny. The economics:

- The bulk of tokens is implementation. Those tokens move to a cheap model
  (`deepseek/deepseek-flash`), while the expensive model only reads specs,
  issues task calls, and runs verification — a small fraction of the total.
- Per-token price dominates, so shifting most tokens to the cheap model
  generally nets a lower total.
- The costs that erode the savings: (1) each cheap subagent re-reads spec/docs,
  duplicating context N times; (2) cheap-model mistakes trigger retries, which
  re-spend those tokens; (3) the orchestrator's own verification tokens.
- Parallelism does **not** reduce token cost (same work total); it only reduces
  wall-clock time.

So the design in this file is what makes it cheap-and-reliable: small isolated
tasks, explicit "Verify" steps the orchestrator actually runs, and the
orchestrator only coordinating. If the cheap model is too weak for a task, the
retry loop costs more than the savings — at that point, have the orchestrator do
that one task itself and note it in the report.
