# Go to Workspace captures

Captured from the release app and CLI both built at `99bfb6bf`, in a fresh
disposable fixture (`--fixture … --screen workspace --select workspace`, two
projects, 33 settled workspaces each). Each PNG is the 1441 × 920 app window
only. All four were opened and checked.

- [Cmd-P with an empty query](switcher-empty.png): one 560px popup under the
  title bar. Home's, treadle's and sample-app's Default and active workspaces
  in sidebar order, each with its sidebar status mark, name, muted project
  name and trailing short status. The first row is the outlined choice; the
  list stops at 12 rows and scrolls.
- [A query matching settled workspaces](switcher-query.png): `terminal` keeps
  only the settled `fixture-terminal-*` rows of both projects, newest first,
  with their muted settled branch marks and "Settled".
- [The Settled group](settled-group.png): after choosing
  `fixture-terminal-9` (Down ×5, Enter), its report is open and treadle's
  Settled group shows the newest three, then `fixture-terminal-9` as the
  selected fourth row, then "Search settled…" with the total, 33. There is no
  Show more row.
- [Search settled…](search-settled.png): clicking that row opens the popup on
  treadle's settled workspaces only, under the muted "Settled in treadle" line,
  without project names.

Escape then removed the popup from the accessibility tree, leaving
`fixture-terminal-9` selected. The fixture was closed with `cua close` and its
temporary directory deleted.

To reproduce, build both binaries and launch as in
[DESIGN.md › Fixture launch for review](../../../DESIGN.md#fixture-launch-for-review),
then `cua key cmd+p`, `cua type terminal`, `cua key down` ×5 and
`cua key enter`, and click the "Search settled, 33 workspaces" button.
