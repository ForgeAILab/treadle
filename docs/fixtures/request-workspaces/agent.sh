#!/bin/sh
set -eu
stty -echo
events="$TREADLE_WORKTREE/.treadle/events.jsonl"
printf '%s\n' \
    '{"type":"step_add","title":"Reproduce the intermittent login failure","after":null}' \
    '{"type":"step_add","title":"Fix the race and verify the login suite","after":null}' \
    '{"type":"plan_ready"}' \
    '{"type":"agent_state","state":"idle","source":"fixture"}' >> "$events"
printf '\033[2J\033[HRequest workspace fixture\n\nRequest: Fix the flaky login test. Keep the assertions.\n\nProposed plan\n  1. Reproduce the intermittent login failure\n  2. Fix the race and verify the login suite\n\nPlan submitted. Waiting for your approval.\n\n› '
while IFS= read -r line; do
    case "$line" in
        *"Plan approved. Start step 1."*)
            printf '%s\n' \
                '{"type":"step","id":"1","status":"in_progress"}' \
                '{"type":"agent_state","state":"working","source":"fixture"}' >> "$events"
            printf '\033[2J\033[HRequest workspace fixture\n\nPlan approved. Start step 1.\n\nStep 1: Reproduce the intermittent login failure\n\nRunning the login test and inspecting the fixture race…\n\nWorking (esc to interrupt)\n'
            ;;
        *"Plan sent back"*)
            printf '%s\n' '{"type":"plan_ready"}' '{"type":"agent_state","state":"idle","source":"fixture"}' >> "$events"
            printf '\033[2J\033[HRequest workspace fixture\n\nFeedback received. Proposed steps revised and resubmitted.\n\n› '
            ;;
    esac
done
