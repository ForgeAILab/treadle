# Human review fixture

Captured from an isolated native `--fixture` runtime at 1441 × 920. The report
fixture was unsettled and `review.human` set to `instead_of_agent`. The seeded
Codex profile kept human review off so the pending list showed this report
beside its existing plan approval. The fixture app was closed after inspection.

- [Report controls and pending decisions](report-context.png)
- [One comment chip, Request changes box and terminal evidence](report-comments.png)
- [Changes and approval retained in review history](review-history.png)

Verified through native window controls:

1. Comment on terminal evidence adds its label and step number to a chip.
2. Remove deletes the chip. Adding it again produces one chip.
3. Cancel and reopen retain the evidence comment and overall note.
4. Cmd-Enter records reviewer `you`, verdict `changes`, the note and
   `On 'Fixture terminal sample' (step 1): …`. The daemon and CLI both report
   Changes requested. The round's `REVIEW.md` contains that quoted note.
5. Approve records a human pass, moves the daemon phase to `done`, removes the
   pending review and retains the earlier changes round and quoted note.
6. The worktree CLI successfully attaches a PNG to the fixture report with
   `capture --task report --image … --label …`; its evidence index retains an
   image entry and file.

The captures use the existing system typography, semantic accent, flat buttons,
textarea and spacing tokens. The pending rows keep the required action below
the title; comment actions stay beside their step or evidence. ENERGY 1 /
RHYTHM 1 / MOTION 1 preserve the workbench's existing hierarchy. The inspected
frames show readable notes, focus feedback and bounded terminal content.

The installed session daemon predates the capture endpoint and rejected direct
uploads, so these screenshots are committed here for review. The updated
fixture daemon accepted the CLI image attachment. Automated check results are
recorded separately by `treadle check --all` for the committed tree.
