# Treadle for iPhone

Derived from [the Mac design](../app/DESIGN.md#3-color-and-material) and the
approved [phone interactions](../docs/research/mobile-app.md#screens-and-interaction-behavior).
Reading this as: a work companion for people supervising their own agents, in
Treadle's calm flat-row language. ENERGY 1 / RHYTHM 1 / MOTION 1.

## 1. Identity and hierarchy

The question, workspace title or connection decision is the focal point.
Canonical status uses the Mac's Lucide row icon, badge dot and attention mark,
beside the daemon's short status name. The repeated motif is a flat full-width
row with a leading identity and at most one status line. A workspace row opens
its agent terminal; workspace details live in the terminal menu. Explanations
and agent output belong in the detail screen, with full text available on tap.
Connection status belongs to the Mac header line, separate from task status.
No shadows, gradients, hero illustrations, new logos or decorative badges.
The Inbox count is the only count badge.

## 2. Color and surfaces

Follow system appearance. Use `systemBackground`, `secondarySystemBackground`,
primary and secondary label colors, and native separators. These preserve
contrast across light/dark and Increase Contrast; do not copy near-black Mac
surfaces into light appearance. Restrained system blue is the action/focus
accent, translating the Mac's blue. Status uses semantic green/amber/red plus
words and symbols; unknown colors fall back to secondary ink, never invented
success. Destructive controls use native destructive roles. Selection and
pressed feedback cover the entire button row. Standard controls supply native
keyboard focus, disabled and pressed appearance.

`TreadleTheme.secondaryInk` is adaptive primary ink at 72% opacity, keeping
small metadata legible on both system backgrounds. Reference contrast is
9.3:1 for black ink on white and 9.3:1 for white ink on #1c1c1e after blending;
normal text requires 4.5:1. Primary text stays at full opacity.

## 3. Type

Use Dynamic Type. Workspaces and Inbox rows use body semibold (17 pt at the
standard size) for titles and subheadline (15 pt) for second lines and times.
A workspace row's chat title follows the name in body weight and secondary
ink. Workspaces section headers use subheadline semibold in secondary ink.
Other screens keep subheadline for row titles, questions, prose and actions,
and caption (12 pt) for status names, profile context, counts and timestamps.
Navigation titles are inline everywhere. The connection line under the
Workspaces title and the terminal subtitle use caption. No large titles,
scaling limits or fixed text heights. Code and terminal text use the same
smaller scale with monospaced ink.
Row titles, chat titles and status lines each truncate to one line, including
at large text sizes; their full strings remain accessible to VoiceOver. Inbox prompts
show up to two lines. Detail headings use at most two lines. Documents and
agent output show three-line previews with
an ellipsis and a native navigation link to the full text. Full document readers
keep Markdown formatting; plain text and code readers retain bounded paging.
VoiceOver combines related row facts and announces status text, not just hue.

## 4. Geometry

Use a 4 pt spacing unit, with a 2 pt gap between a row title and its status.
Workspaces and Inbox rows are about 72 pt tall at the default text size. Their
status icons are 24 pt, with 8 pt badge dots on a 2 pt ring that matches the
row background; both scale with Dynamic Type. Separators start where the text
starts. Other rows keep 4 pt vertical content insets inside a 44 pt minimum
height. Their icons start at 14 pt and scale with caption text. Their badge
dots are 6 pt, with a 1.5 pt surface ring and 2 pt overhang, matching the Mac's
mark geometry. Use 8 pt between icon/text, 12 pt between detail sections and
16 pt horizontal insets. Remove native extra row insets on compact rows. Every
action keeps at least a 44 by 44 pt touch area; rows grow with Dynamic Type.
Use native List/Form, NavigationStack, sheets and safe areas so keyboards and
bottom chrome do not hide the last action. No desktop multi-column compression;
the only second column is the iPad split in regular width (§6).

## 5. Shared primitives and states

- `TreadleRow`: a full-width button label with contentShape, flexible title and
  subtitle, leading status and optional trailing content. Independent trailing
  buttons are siblings, never nested buttons. Native pressed/focus states.
- Workspace row: the status mark, the title, the chat title, the time and a
  disclosure chevron. The title is the workspace name by the Mac's rule:
  `label`, else the branch without `treadle/`, else `title`. Each project's
  Default workspace reads Default and has the House icon. The chat title is
  the agent's own terminal title, the workspace task's `chat_title`, Default
  rows included. It follows the name on the first line in body style and
  secondary ink. The name keeps up to about 62% of the line's width and the
  chat title takes the rest; both truncate with an ellipsis. A row with no
  chat title shows only the name. VoiceOver reads the chat title after the
  name. The second line shows the status name, " · "
  and the project name, in secondary ink. Attention states put the attention
  mark (`◐` or `!`) first. A tap opens the workspace's main terminal
  (`BoardCatalog.mainTerminal(in:)`) and marks its attention seen. A workspace
  with no terminal opens its status page instead. The long-press menu has
  Workspace details and Copy branch.
- Time label: the newest `last_progress_at` among the workspace and its agents.
  It reads "now" under one minute, then the Mac's age format: `4m` under an
  hour, `6h` under a day, then `2d`. There is no label without a time. Labels
  refresh every minute. Inbox ages use the same format without "now".
- List sections: rows whose status mark shows the attention mark (`◐` or `!`)
  sit in a "Needs you" section on top, and every other row follows under
  "Everything else". The `StatusMark` rule decides, not a list of status keys.
  When no row needs you, neither header shows and the list is one flat list.
  The project filter applies to both sections.
- List order, inside each section: live workspaces newest first, then live
  workspaces with no time by name, then merged-and-kept workspaces
  (`workspace_status.key == "merged"`) newest first. Settled workspaces don't
  show.
- Search: the field reads "Search workspaces and terminals". Workspaces match
  on the workspace name, task id, branch without `treadle/`, title, chat title
  and project name. Terminals match on their title, chat title, workspace name
  or project name. Both ignore case. A workspace's own main agent terminal
  (`BoardCatalog.mainTerminal(in:)`) isn't listed, because its row already
  opens it. Settled workspaces aren't in the snapshot, so search can't find
  them; merged-and-kept workspaces show with their marks. While the query is
  non-empty, results replace the list: a "Workspaces" section of normal rows
  without the Needs you split, then a "Terminals" section. An empty section is
  hidden, and no results at all show the standard "No Results" view.
- Terminal result row: the identity icon the terminal menu uses (the agent
  logo, or Terminal for a shell), the terminal's name as the terminal menu
  names it, and a disclosure chevron, with no time. The second line shows the
  status, as the terminal menu names it, then " · " workspace name " · "
  project, in secondary ink. A tap pushes the workspace terminal screen with
  that terminal selected, the same screen a workspace row opens.
- Inbox row: the workspace mark, the workspace name and the need's age, the
  prompt in up to two lines, then the project name. The list covers all
  projects, oldest first by each need's `since`, under the header
  "All projects · oldest first". A tap opens the workspace status page, where
  the need is answered.
- Terminal header: the title is the workspace name. The subtitle shows the
  selected terminal's identity icon (the agent logo, or Terminal for a shell),
  its name, " · ", its status mark and its status name. The back button keeps
  the count of other workspaces that need you.
- Terminal menu: the layers button opens a section titled with the workspace
  name. It has one item per terminal, with its name, status and identity icon,
  and a checkmark on the selected one. After a separator, Workspace details
  opens the workspace status page inside the terminal's navigation.
- Terminal keys: a key row under the terminal scrolls sideways. In order:
  Keyboard, Esc, ⇧Tab, Tab, the arrow pad, ^C, Ctrl, Opt, Return and Paste.
  Keyboard takes control and raises the system keyboard. Tapping the terminal
  doesn't take control; pan and pinch keep working. Ctrl and Opt apply to the
  next key only, from the key row or the system keyboard; Opt sends Esc before
  it. ⇧Tab and ^C are text keys, like Esc and Tab. ⇧Tab sends Shift-Tab; Ctrl
  doesn't apply to it and stays armed for the next key. ^C sends Ctrl-C at
  once, whatever Ctrl's state. Paste keeps the multi-line confirmation. A key
  takes control first when the phone lacks it. A chevron-down hide button sits
  at the row's right end, outside the scrolling part. The row ends in a plain
  clip, with no fade.
- Arrow pad: one 44 × 44 pt key with the `move` icon, in place of four arrow
  keys. A drag that starts on it sends one arrow each time the finger travels
  16 pt along the stronger axis since the last arrow, so a drag that turns
  switches direction. When the finger then rests more than 16 pt from where
  the drag started, the last arrow repeats after 0.4 s, then every 0.1 s,
  until the finger comes back within 16 pt or lifts. A tap sends nothing. An
  armed Ctrl or Opt applies to the first arrow of a drag only. Arrows keep
  their order in the input queue, and those that pile up while a request is in
  flight go together in the next one. Dragging the pad doesn't scroll the key
  row. VoiceOver reads "Arrow keys" with the hint "Drag in a direction", and
  offers Up, Down, Left and Right actions that each send one arrow.
- Message box: on an agent terminal, a photo button, then a mic button, then a
  box that grows to about five lines and then scrolls; a shell has no photo
  button. The placeholder is "Message <workspace name>". An arrow-up Send
  button sits at the box's trailing edge and is enabled for non-whitespace
  text or at least one image. Send pastes the message, presses Return and
  clears the box, taking control first when needed. An agent terminal gets a
  multi-line message at once. A shell asks "Paste multiple lines?" before a
  message of more than one line, with Send as the confirm button. A failure or
  unknown outcome keeps the text and images. Send errors show on one line
  above the key row, in secondary ink.
- Photos: agent terminals only, because on a shell a path sent with Return
  would run as a command. The round 44 pt photo button with the `image-plus`
  icon sits left of the mic. It opens the system photo picker, images only,
  which needs no library permission. When the clipboard holds an image, Paste
  in the message box attaches it; the key row's Paste still pastes text into
  the terminal. A message takes up to 4 images, and the picker allows as many
  as are left. With 4 attached, the photo button is disabled with the hint
  "Up to 4 images". A PNG stays PNG; anything else, HEIC for example, becomes
  JPEG at quality 0.9. Images are never downscaled. One over 10 MB (10 MiB)
  after that isn't attached, and one line says "Images must be 10 MB or
  smaller".
- Thumbnails: 52 × 76 pt, in a row above the text inside the box, in the order
  added. Each has an `x` remove button with a 44 pt touch target. VoiceOver
  reads "Image 1 of 2, 1.2 MB", and the remove button reads "Remove image 1".
- Sending images: Send takes control, uploads the images one at a time in
  order, then sends one message: the text, a blank line, then one absolute
  path per line. With no text, it sends just the paths. The Mac saves each
  image under the workspace's `.treadle/attachments/`, which is never
  committed. While uploading, Send shows progress and can't be pressed again.
  If an upload or the send fails, nothing more is sent: the text and every
  image stay in the box, and the error shows on the error row. Files already
  uploaded stay on the Mac, and a retry uploads every image again.
- Hide and show: hiding removes the key row and message box, dismisses the
  keyboard, keeps the draft and gives control back at once. The terminal then
  takes the full height, with a round chevron-up show button at the bottom
  right, above the home indicator. Showing doesn't take control. The choice is
  remembered across terminals and launches and starts shown. Drafts, images
  included, are kept per terminal in memory while the app runs, never on disk;
  Forget Mac clears them. Saved screens show no input area and no show button.
- Dictation: the mic uses on-device speech recognition only. A tap starts
  recording and shows that it is recording; a second tap or silence stops it.
  The transcript is appended to the message box and never sent by itself.
  The first tap asks for microphone and speech permission. The mic stays
  disabled when permission is denied or the language has no on-device
  recognizer; its hint says why, and a tap shows a one-line message.
- `StatusMark`: the Mac row icon, badge dot and trailing mark for daemon keys.
  Small amber and green marks use adaptive ink: light #9C6500/#2C763B and
  dark #DEC184/#A1C181. Claude uses light #B74723 / dark #FF7043. These preserve
  the Mac's hue roles while exceeding 4.5:1 on both phone row surfaces.
- `StatusLabel`: one canonical status name and optional `StatusMark`.
  No progress-to-status inference. Color supports the text; it does not replace it.
- `MacIconView` / `MacLabel`: template SVGs copied from the Mac's Lucide assets
  and agent logos. Use these for all app-owned icons; the app uses no SF
  Symbols. Full Lucide/Feather and agent notices are bundled unchanged and
  readable under Mac connection settings → Acknowledgements.
  Native menu items use standard `Label(title, image:)` with the same assets,
  preserving SwiftUI's native menu titles and accessibility identifiers.
- `CompactText` / `PlanDocumentPreview`: three-line navigation-link previews.
  The preview bounds its input to 512 characters; the destination keeps the full
  source. Native chevrons communicate that the text opens, without an extra CTA.
- `ConnectionHeader`: Mac name plus observed state or cached timestamp. Never
  label available/connected before a successful authenticated session/snapshot.
  Workspaces shows the same text on one line under its title menu, for example
  "Connected · MacBook Pro".
- `ActionButton`: exact verb, minimum target, pending progress label, disabled
  duplicate submission. Destructive semantics where appropriate.
- `LoadStateView`: explicit loading text, verified empty text, or actionable
  error with Retry. Cached state keeps its timestamp and connection warning.
- `SecondaryPicker`: native segmented picker for Steps/Changes or local modes;
  do not use capsules as container styling.

Pairing displays endpoint first, then scope and exact confirmation code. Show
“Confirm this code and choose Pair on your Mac”; approval is never implied by
a phone tap. Denied camera access offers Settings and Scan again; an expired
code asks for a new QR. Foreground notification preference reports observed
permission. Forget Mac uses a destructive confirmation.

## 6. Navigation, accessibility and motion

There are two tabs, Workspaces and Merge. The Workspaces navigation bar has the
gear for Mac connection settings, the "All projects" title menu with the
connection line under it, and the Inbox button. A search field sits under it.
The title menu lists All projects, then each project, with the Home folder as
Home. Picking a project filters the list, in both sections, on the phone only.
The subscription stays All projects, so the Inbox count always covers every
project.
The needs themselves sit behind the Inbox button. Its count is the number of
needs across all projects, with nothing shown when there are none. It pushes a
Needs you screen with a back button to Workspaces. The list's Needs you
section is separate: it holds the workspace rows with an attention mark, under
the project filter.
A row tap opens the workspace's agent terminal, and workspace details live in
the terminal menu. A terminal search result opens that terminal. The terminal
opens from rows, from search, from workspace status pages and from
notifications.

On iPad the layout follows the horizontal size class, not the device. Regular
width splits: the Workspaces screen as it is (title menu, Inbox button,
search, sections and rows) fills a 380 pt left column, with the selected row
highlighted. The right column shows what a row tap pushes on iPhone, with the
same header, terminal menu, key row and message box: a workspace's terminal,
a terminal search result or a status page. Workspace details from the
terminal menu push inside the right column. Before anything is picked, it
shows "Select a workspace" in secondary ink. The Inbox button shows the Needs
you list in the left column, with a back button, and a need opens its status
page in the right column. Compact width, including a narrow Split View or
Slide Over, uses the iPhone navigation. Changing width keeps the selected
workspace open without reopening its terminal session. The app resizes the
Mac terminal only while it holds control, so a wider column is just a wider
fit. Tabs are the system TabView, which iPadOS draws its own way (at the top
on iPadOS 18 and later); never build a custom tab bar to imitate the iPhone.
Merge stays one full-width screen.

Required actions are visible
without hover or swipe. Standard native keyboard/VoiceOver navigation and
Escape dismissal apply. Respect Reduce Motion; only system navigation/loading
motion. No pulsing task rows, status celebration or background animation.

## 7. Verification

Use simulator UI tests and inspected captures for light/dark, large text,
loading, empty, error, row activation and pairing states. The Needs you
section, chat titles, terminal search results, the key row with the arrow pad,
and the photo button with a thumbnail are captured in light, dark and the
largest accessibility text size. The check suite runs on one iPhone
simulator; the iPad split is captured in landscape, light and dark, on an iPad
simulator for review. Fixture mode is
explicitly labeled as sample data and never grants real approval authority.
Physical-device camera, signing and reinstall behavior remain separate checks.
Written reasons: Mac icons make the same work recognizable across devices;
44 pt detail rows fit more work without reducing touch targets; roomier
Workspaces and Inbox rows keep the main list easy to scan; subheadline/caption
keep Dynamic Type while reducing visual size; three-line previews keep decisions
near their context without discarding source text. A Needs you section on top
of the flat list, rather than Herdr's full grouping, puts waiting work first
while everything else keeps the activity order the user chose from cmux.
Flat rows fit work summaries;
system type scales; whitespace
separates facts from authorization; blue identifies actions; status symbols
make color optional; native surfaces adapt to accessibility settings.

## Reference

The cmux iPhone app is reference 1 for the 2026-11-08 redesign. Taken from it:
the flat list, roomier rows, the terminal keys and the message box. Not taken:
colored avatars, glass toolbars, answer cards and attachments. Rows keep the
Mac status marks. The 2026-11-18 redesign later added photos to the message
box (§5).

## Status marks

The [Mac Status marks table](../app/DESIGN.md#status-marks) is the single visual
contract. `StatusMarkTests.testStatusMarksMatchMacTable` reads its 32 matching
Project, Default workspace, Workspace / branch, Agent / Reviewer agent, Shell,
Run and Check rules directly, including their state keys, icon, ink, dot and
trailing mark. Desktop-only rows and the Specs text-glyph table have no phone
counterpart. Do not maintain a second SF Symbol table here.

Workspace marks use `workspace_status.key`, with House for Default,
GitBranch for branches, ListChecks for plan approval and GitMerge for merged
work. Active work has a green badge; quiet and ready work have a muted badge.
Attention uses amber ink and a badge plus `◐` or `!`. Merged work keeps the
small verified check until settled; settled work has no activity badge.
Needs you uses the matching workspace mark when its task is present; an absent
task falls back to an amber branch mark (ListChecks for plan approval).
Agent rows use their own `agents[].status` and never borrow workspace merge
state. An unavailable agent status omits its status label and activity badge.

The snapshot's `agents[].who` is a profile label, not a CLI identity. Visible
agent rows read the existing project-qualified task-detail endpoint for its
explicit `agent` field. Codex, Claude, pi and Grok use the Mac logos; Smith uses
Hammer. Missing, failed or unknown identities use the neutral Terminal icon;
never guess from a custom profile name. A new run (or task revision before a
run exists) triggers a fresh read; routine status updates reuse the verified logo.
Claude's orange maps to `TreadleTheme.claude`; Smith stays green; other
known logos use primary ink. Paused agent names are muted while logos stay at
normal opacity.

Shell uses Terminal and Run uses Play. Check uses Terminal with muted, accent,
green or red badge for waiting/idle, working, passed or failed. Wire `running`
maps to the Mac's working presentation and check `queued` to waiting. The
daemon's `check_slot_wait` flag wins over a retained check result and adds the
Mac's quiet trailing Clock to workspace rows, except conflict attention takes
priority. A project with a waiting check uses the quiet Folder/Clock mark unless
one of its workspaces needs attention. Terminal agent headers reuse the same
verified CLI identity read as agent rows. No progress, authorization, saved screen or connection state implies
success. Unknown state keys retain a neutral identity without an activity dot.

Ink roles resolve centrally: row ink uses primary, muted uses
`TreadleTheme.secondaryInk`, accent uses the system accent, green uses
`TreadleTheme.green`, red uses system red and amber uses `TreadleTheme.amber`.
Badge rings match the row surface, including inset grouped detail rows.
Status text stays primary. The icon
and badge are hidden from VoiceOver because the adjacent status names the state.

## Navigation icon choices

All assets are unmodified SVGs from the Mac's `gpui-kit-assets` 0.8.1 Lucide
bundle or `app/assets/agents/`, compiled as preserved template vectors.

| Phone control | Lucide icon | Reason |
|---|---|---|
| Workspaces tab | `list` | Opens the workspace list; no exact Mac tab exists. |
| Inbox button | `inbox` | Pending requests arrive here; no exact Mac control exists. |
| Merge tab and merge action | `git-merge` | Same action as the Mac Merge inspector. |
| Mac connection settings | `settings` | Matches Mac settings. |
| Project scope and project rows | `folder` | Matches Mac project rows. |
| Terminal menu | `layers`; agent logo or `terminal`, and `check` for choices | Chooses a pane and identifies the selected terminal. |
| Pair a Mac | `monitor` | Identifies the Mac endpoint. |
| Sample data | `test-tube-diagonal` | Identifies fixture content. |
| Workspace details / copy branch / text | `info` / `copy` / `file-text` | Names the corresponding action or source. |
| Disclosure and back | `chevron-*` | Matches their directional action. |
| Keyboard key | `keyboard` | Raises the system keyboard for the terminal. |
| Arrow pad | `move` | One key for all four arrows; the drag picks the direction. |
| Return key | `corner-down-left` | Matches the Return key. |
| Paste key | `clipboard-paste` | Pastes the clipboard. |
| Hide and show input | `chevron-down` / `chevron-up` | Moves the input area out of and back into view. |
| Photo / remove image | `image-plus` / `x` | Adds a photo to the message; removes a thumbnail. |
| Dictation | `mic` | Starts and stops on-device dictation. |
| Send message | `arrow-up` | Sends the message box. |
| Workspace disposition selection | `circle-check` / `circle` | Distinguishes the selected native choice. |

Native navigation chrome and the system keyboard retain their platform
behavior. The app uses no SF Symbols.
