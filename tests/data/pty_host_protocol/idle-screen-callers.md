# Quiet screen read trace (t827, 2026-11-11)

Base: `c1fa7b0e` (B7 `e37735f6`, B8 `c1fa7b0e`). The hosted fixture
`quiet_ticks_share_one_screen_request` paints `ready`, then runs four real
`tick_once` passes for one live Claude worker. Its pre-fix RPC counts are
**14, 14, 14, 63**. Counts include metadata getters, which use the same
`read_screen` command as visible-screen reads.

| Caller (base line) | Ordinary tick | Fourth tick |
| --- | ---: | ---: |
| `monitor::observe_progress` (596), visible text | 1 | 1 |
| `agent_errors::working` (145), visible text | 2 | 8 |
| `agent_errors::working` (158), program reports | 2 | 8 |
| `agent_errors::error` (171), visible screen | 2 | 8 |
| `agent_errors::error` (173), program reports | 2 | 8 |
| `agent_errors::has_draft` (230), composer | 2 | 8 |
| `views::program_status_record` (244), program reports | 1 | 7 |
| `views::live_status_at` (341), visible screen | 1 | 6 |
| `views::live_status_at` (426), heuristic's `has_live_screen` | 1 | 6 |
| `away::question_catalog` (60), remote prompt | 0 | 1 |
| `views::projected_view` (690), chat title | 0 | 1 |
| `views::projected_view` (768), tail | 0 | 1 |
| **Total** | **14** | **63** |

The ordinary path is progress observation (1), error scheduling (5), and
review eligibility's live status (8). Each live-status evaluation first
calls `agent_errors::row/current/observe` (5), then reads the screen, reports
and heuristic (3). The fourth tick adds board projection, workspace status,
phase, activity status and Needs you evaluations, plus question/title/tail.
The table counts leaf callers, so nested paths are not double-counted.

Counts depend on the screen, agent and run. A busy indicator or young Working
hook skips the report read in `working`; known errors and dialogs return
early. Codex adds `away::queued_codex_count` (one `has_live_screen` and one
screen read), `queued_codex_question` (one of each), and
`views::codex_question` (one panel read when reached). A waiting workspace
can add `views::blocking_prompt` (one report and one screen read) and
`program_status_record` (one read). Trust auto-answer scheduling adds that
blocking-prompt pair and one trust-menu read for an eligible worktree.
Auto-hibernation adds another live-status evaluation for a resumable run;
`account_time` does so every tenth tick. `restore::resume_failure` adds the
blocking-prompt pair and one busy-indicator read only with a saved failure.
`glance` reads a title each call and a screen on a changed screen-source key;
it is used by away/lead routing, not unconditionally on every tick.

The separate 500 ms restore checkpoint observer calls `busy -> task_view`;
it repeats the board's status checks. HTTP board/task/terminal metadata polls
also repeat these paths. Together these explain B7's roughly 110 RPC/s/agent;
14 or 63 on the ticker alone is not the total server request rate.

`input`, `tell`, kickoff confirmation, trust answer verification, captures,
peek and viewer attachment are command or action reads, not unconditional
quiet tick callers. They must keep fetching current screens.

Comparing `e37735f6^1..e37735f6` shows the same checks on pre-B7 main. B7
extracted `tick_once` and moved synchronous work to bounded blocking pools;
the facade already implemented reports, title and foreground with
`view(0, 0)` and `has_live_screen` with visible text. The host split made
existing redundant reads cross-process. This confirms the approved cause
and requires no protocol change.

The baseline targeted test failed with `requests per tick: [14, 14, 14, 63]`.
The request counter increments immediately before sending `ReadScreen`;
the per-caller map is test-only and uses propagated source locations.
