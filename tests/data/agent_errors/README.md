# Agent error endings

These are reconstructed terminal excerpts, not captured user sessions. No user's
agent was driven to collect them. Claude's error wording comes from its
[error reference](https://code.claude.com/docs/en/errors). Codex's wording comes
from its [protocol error definitions](https://github.com/openai/codex/blob/main/codex-rs/protocol/src/error.rs).
The capacity regression also uses the message supplied in task t434. Generic
unknown-error, offline, and profile-denial cases exercise classification without
claiming to be verbatim CLI output. Composer framing is representative.

Crash fixtures are isolated child processes with a nonzero exit status in the
retry module's tests, rather than a screen message.
