# Phone status marks

Captured on an iPhone 16 Pro simulator with iOS 18.6 and XXX Large text.
Each image is a `simctl io screenshot` written under `/private/tmp`, then
copied here. All screens show labeled
contract sample data. Board captures show its project workspace list.

| Screen | Light | Dark |
|---|---|---|
| Needs you | [Light](needs-light.png) | [Dark](needs-dark.png) |
| Board workspaces | [Light](board-light.png) | [Dark](board-dark.png) |

Inspected all four captures: every verified Needs you row shares the amber half
circle, including the t45 review need. Board retains each task's own daemon
colour, including accent for awaiting human review; draft is neutral.
Text wraps within the phone, primary text remains legible, and the same mark
appears on Needs you and Board. Native SF Symbols supply their light/dark
appearance variants.

`StatusMarkTests.testStatusMarksMatchDesignAndContractFixtures` reads the table
in `ios/DESIGN.md` and compares actual PNG renders to its symbols and colour
roles in both appearances. It covers every task/check/terminal presentation
in the contract JSON fixtures, neutral unknown keys and colour roles, plain
idle, and suppression of workspace merge state on agent rows.
`testEveryVerifiedNeedUsesAmberWaitingMark` renders every fixture need as amber,
including needs whose source task has an accent status, while checking that
the source task's own mark remains accent for Board and Workspace.

The focused run also exercises Board identity and native navigation. Existing
Approvals/Merge screen and Terminal Watch/Type checks exercise the updated
call sites. The task's final `treadle check` records the full committed-tree
result on the progress board.
