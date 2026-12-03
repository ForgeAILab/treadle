# Terminal handoff

I4 presents `TerminalScreen(client:terminal:)` inside a NavigationStack as a
task destination. The descriptor is a project-qualified `RemoteTerminal` from
the verified snapshot. Construction does no work. Appearance while active
starts the selected subscription; disappearance, view dismantling and inactive
scene phase stop it. Returning to foreground opens a fresh parser in Watch.
Only one session may be selected across destinations.
Changing Dynamic Type also reopens in Watch with the new font; changing the
font on a populated SwiftTerm view would first reflow it at the old geometry.

For an externally retained session, use `TerminalScreen(session:)` and call
`session.revoke()` on Forget Mac, revoked credentials or machine changes.
Calling `stop()` also drops the parser, display link, resize/idle/input tasks
and socket. `reconnect()` is a foreground network-path reset. Neither API
retains or replays human input. Core owns auth headers and the receive deadline.

`TerminalResources.views` and `.subscriptions` count active rendering resources,
not SwiftUI value construction. They must both be zero after departure and
never exceed one. Session tests assert these values during replacement and
teardown. No terminal is created for a Board row or preview.

Watch displays the daemon grid, with a scroll/zoom viewport. Only Type fits
the viewport, after 250 ms, clamping to 20–300 columns and 6–200 rows. A daemon
control update applies the acknowledged size without calling SwiftTerm's
soft-resetting `TerminalView.resize`. Type uses the keyboard encoder; accessory
keys and paste use the daemon's guarded named-input HTTP route. Multiline paste
is held in memory until confirmed, sends `paste:true`, and never adds Enter.
The daemon chooses bracketed-paste wrapping from its current terminal mode.

Every transport failure discards queued input. No authorization or input POST
is retried. The receive loop reconnects with jittered backoff capped at 30 s;
401/4001 stops it. A successful reconnect supplies a new export and Watch mode.
Mac takeover clears Ctrl, paste confirmation and unsent input immediately.
Resize/output never renew the 60-second human-input timer.

OSC clipboard access, bells, notifications, title/pwd changes and link opening
have no host side effects. Human Paste is the only clipboard read; SwiftTerm's
built-in paste action is overridden so hardware/menu Paste follows the same
confirmation. Autocorrect, capitalization, spell checking and smart quotes/dashes
are disabled. Terminal bytes and control ownership remain daemon authority.

The UI follows `ios/DESIGN.md`: system surfaces/type and native segmented
controls keep connection facts separate from control authorization; the grid
is the focal content; 16 pt insets and 4/8 pt spacing follow the shared scale;
44 pt accessory targets scroll horizontally when necessary. Blue is reserved
for native actions. Terminal colors come from the daemon export. No new asset,
navigation hierarchy, status claim or motion system is introduced.

SwiftTerm's pinned build-info plugin needs one local Xcode Trust & Enable on a
new developer machine. This machine approved that exact revision through
Xcode; no global validation bypass or check-script edit was needed. See
[the spike notes](terminal-spike.md).
