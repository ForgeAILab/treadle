# SwiftTerm spike

Pinned SwiftTerm v1.20.0, revision
`5d14406844143538cd8f8851d2d8a67c1fe443e5`. Xcode resolves and locks
swift-argument-parser 1.8.2 transitively. Debug uses `ONLY_ACTIVE_ARCH=YES`:
without it the handmade project builds x86_64 while SwiftPM builds arm64,
making the SwiftTerm module unavailable to the app.

Four `TerminalSpikeTests` passed on the task-owned iPhone 16 / iOS 18.6
simulator using Xcode 27. The focused invocation used
`-skipPackagePluginValidation`; SwiftTerm includes a build-info generator.
The unmodified foundation check requires that plugin to be approved locally.
The plugin invokes its checked-in generator to write source-control metadata
under the package build directory. No repository-wide validation bypass is set.

`Tests/Terminal/Fixtures/daemon-capture.json` records an actual disposable
daemon's Ghostty export (6,554 bytes) and ordered PTY output (37 and 28 bytes).
The daemon used `/private/tmp/t277-daemon`, a private TREADLE_HOME, a new Git
repository and its own Unix socket. Its only shell ran a synthetic Python
fixture. No user terminal was attached. Tests compare the daemon's screen and
cursor with SwiftTerm, including café, CJK, a skin-tone ZWJ emoji, scrollback,
alternate-screen entry/exit and the live suffix. C0 additionally verifies a
Unicode scalar split between binary frames and query suppression.

`Tests/Terminal/Evidence/terminal-spike.png` was captured with `simctl io screenshot`
under `/private/tmp`, copied here and visually inspected. It shows the actual
daemon export and live suffix, including retained history and Unicode.

Parser replies enter `send(source: Terminal, data:)`; UIKit human input enters
`send(data:)`. Overriding only the former suppresses parser replies without
discarding human input. Never forward all terminal callbacks indiscriminately.
SwiftTerm text assertions need its character provider and must skip wide-cell
continuations; `getBufferAsData()` alone does not reconstruct grapheme entries.

This representative replay passed. It is not a claim of complete VT/Unicode
equivalence or physical-phone performance. Keep the 4 MiB daemon replay cap,
10,000-line retained-history default and one visible parser. Graphics, large
repaint traffic and physical-device memory/CPU remain device-pass observations.
