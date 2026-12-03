# Debug accessibility verification

Baseline: `main` at `a4cc55628f6afadca788b0fda8c9e8e98548629b`, archived into an
isolated source directory. The original registry GPUI dependency and unmodified
application sources reproduced the duplicate accessibility-node assertion in
both existing Plan render tests when run with `GPUI_A11Y_ACTIVE=1`.

```sh
GPUI_A11Y_ACTIVE=1 RUST_BACKTRACE=full cargo test --offline \
  --manifest-path app/Cargo.toml --bin treadle-app ui::plan_review \
  -- --test-threads=1
```

Both failures reported node `#341088045305396012` at `gpui-fast`'s
`window/a11y.rs:422`. A separate, private diagnostic copy of GPUI printed node
paths immediately before the unchanged assertion. It identified two labels
with the same path ending in:

```text
projects-panel / projects-scroll / workspace-menu-proposal /
workspace-row-proposal / workspace-proposal / workspace-status-glyph
```

The existing status-tooltip helper assigns that ID to both the leading mark
and trailing phase of a workspace row. The Plan change now gives its leading
mark a task-specific parent scope. Plan controls, document switches, runner
and peer/index lead pickers also have task-specific IDs; creation-form controls
and the Settings approval switch use their entity/scope identities.

After that change, all three Plan render tests pass with accessibility active,
including document switching, notes, picker selections, long-plan scrolling,
project-setting synchronization and sidebar/report/notification navigation.
The shared picker keeps its existing model-field and reviewer behavior.

Non-Plan workspace rows retain the baseline issue. The required application
captures use release as authorized by the workspace lead. No accessibility
assertion was disabled and no diagnostic dependency change is included here.
The private diagnostic sources, logs and build cache remain outside the repo.
