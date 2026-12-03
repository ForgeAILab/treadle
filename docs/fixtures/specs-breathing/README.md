# Specs breathing dots

[Dim phase](dim.png) and [bright phase](bright.png) are unmodified window
captures from the rebuilt app launched with `treadle cua launch`. The blue CLI
roll-up and Collision radar task pulse together. Board, Core and the goal keep
their solid amber attention dots. Counts, draft tags, memory badges and row
positions retain the existing layout. Both PNGs were opened and inspected.

At the centres of the two blue dots, the dim capture has RGB (56, 82, 110)
and the bright capture has RGB (115, 171, 229). The amber module dot remains
RGB (222, 193, 132) in both captures. The shared clock uses a two-second cosine
cycle from 0.4 to 1.0 opacity, sampled at 15 Hz. Merging retains the daemon's
green ink and shares the busy pulse. Other glyphs and amber dots remain solid.

## CPU

The [static baseline](static.png) was built from `93f54e0`. The baseline and
changed app used dev builds on this Mac with one working stub Codex agent,
one waiting stub agent, and a visible, maximized Specs window. Each sample
lasted 15 seconds after startup. Only the app process was measured; the
fixture daemon and stub agents are separate processes.

| Version | CPU, percent of one core |
| --- | ---: |
| Static baseline | 0.095% |
| Shared breathing pulse | 0.486% |

[Raw measurements](cpu.json) contain the process IDs, elapsed time and
`proc_pid_rusage(RUSAGE_INFO_V2)` user/system counters. The calculation is
`100 * delta(user_ns + system_ns) / elapsed_seconds / 1e9`. Earlier covered
window samples were discarded because occlusion correctly stops the timer.
These are short local samples, not a general performance benchmark.

## Reproduce

Use `app/tests/data/spec_activity_fixture.py` as a disposable `TREADLE_BIN`
wrapper. For this capture its CLI path was set to the installed Treadle CLI;
only `workspace` and `request` were retained/dispatched, with `workspace`
assigned to CLI and `request` assigned to Board. No real agent runs. Launch
the rebuilt app with `--fixture <temporary-directory> --screen specs
--projects 1` through the installed `treadle cua launch`. Captures here used
a temporary app bundle containing that binary and a launcher supplying these
arguments. Use a fresh temporary fixture directory for each baseline/change.

Keep the fixture visible while sampling: a covered window intentionally
does not animate. Capture two phases through `treadle cua screenshot --pid
<fixture-pid>`, then close the fixture through `treadle cua close`.

## Native verification

- `cargo test --manifest-path app/Cargo.toml --bin treadle-app ui::spec`: 37 passed.
- `surfaces_cannot_restore_removed_status_derivations`: passed.
- Tests cover all daemon glyphs, the two-second opacity curve, a single clock
  updating only dot views for 45 ticks without rendering their parent,
  window hide/show, clipping, removal, reduced motion, solid amber, and
  synchronized task/ancestor opacities in the actual Specs rows.
- Changed Rust files pass rustfmt; `git diff --check` passes.

Design gate:

- Hard gate PASS: native build and focused tests pass; both phase captures
  retain accessible status descriptions, counts and unclipped rows.
- Purpose gate PASS: only existing busy marks pulse to communicate ongoing
  work; attention marks remain solid and reduced motion disables the timer.
- Liveliness PASS: the compact workbench keeps ENERGY 1 / RHYTHM 1 / MOTION 1;
  the pulse serves the existing busy state and adds no decorative surface.
- Craftsmanship PASS: real Specs-row tests verify synchronized marks and
  disclosure behaviour; both inspected phase captures retain existing geometry.
