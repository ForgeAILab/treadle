# Agent catalog captures

Captured 2026-10-30 from the worktree's native debug app, launched through
Treadle's `cua launch` with an isolated `--fixture` directory and the matching
CLI. The daemon found Claude, Codex, Smith, Grok and pi on its PATH. The fixture
was closed after inspection.

- [Launcher](launcher.png): a shell workspace was created and its shell closed.
  All five installed agents and Shell remain available; pi and Shell wrap onto
  the second row. Grok and pi use their monochrome marks.
- [Default workspace](default.png): the project-folder card shows all five
  agents and Shell in two rows without clipping.
- [New workspace picker](workspace-picker.png): plain agents appear in catalog
  order, followed by enabled profiles. Home moves to the first entry; Escape
  dismisses the picker and form.

The native UI tests also exercise a 310px launcher, missing-command filtering,
configured custom adapters, generic terminal icons and the profile editor's
“not installed” suffix. The daemon integration test removes pi from a fake
PATH and verifies both catalog and version listings, then exercises the update
recipes. A fake Grok covers kickoff, brief, updater suppression, blocking
trust/sign-in/approval screens, idle status, hibernate and same-session wake.

Live Grok 1.0.70 was launched in shell tab `t182.1` with an assigned UUID,
`--rules`, positional kickoff and `GROK_DISABLE_AUTOUPDATER=1`. It returned
`TREADLE_GROK_OK`; `--resume` reopened that conversation. The installed build
rejects `--plugin-dir`, so status uses screen activity and output quietness.

UI review:

- Hard gate PASS: the 310px native test checks visible, contained wrapping tiles;
  live launcher and Default captures show no clipping.
- Purpose gate PASS: existing workbench tokens and controls are retained;
  vendor marks identify agents and the terminal icon identifies custom CLIs.
- Liveliness PASS: ENERGY 1 / RHYTHM 1 / MOTION 1 follows `app/DESIGN.md`;
  the launcher remains the focal action with existing hover and focus treatment.
- Craftsmanship PASS: required root/app suites passed with zero warnings;
  picker keyboard navigation and dismissal were exercised in the live fixture.
