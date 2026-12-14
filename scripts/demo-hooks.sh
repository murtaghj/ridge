#!/bin/bash
# A stand-in "claude" that reports through Ridge's hook channel, as the real
# Claude Code does once the add-on is installed. Self-playing.
#
#   SHELL=$PWD/scripts/demo-hooks.sh ./target/release/ridge
#
# Each round: works in silence (the tab spins anyway), asks permission and
# waits for the answer (in the tab, or from the needs-you list), then works
# on and finishes, or stops if denied.
report() { # event [message]
    printf '{"session_id":"demo-0001","hook_event_name":"%s","message":"%s"}' "$1" "$2" | "$RIDGE_BIN" hook
}
# A permission request: prints the decision when Ridge answers it.
ask() {
    printf '{"session_id":"demo-0001","hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"npm test -- auth"},"permission_suggestions":[{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"npm test *"}],"behavior":"allow","destination":"localSettings"}]}' | "$RIDGE_BIN" hook
}
export -f report ask
export answer="${TMPDIR:-/tmp}/ridge-demo-answer-$$"

exec -a claude bash -c '
    printf "\033]2;Fix the login redirect\007"
    sleep 3
    while :; do
        report UserPromptSubmit
        printf "> fix the login redirect\n  (working silently for 8 s: no output, the tab still spins)\n"
        sleep 8
        ask > "$answer" &
        printf "  Run npm test -- auth?  (any key here answers in the tab, or use the needs-you list)\n"
        said=
        while [ -z "$said" ]; do
            if IFS= read -rsn1 -t 1 key; then said="answered in the tab"; kill $! 2>/dev/null; fi
            if [ -s "$answer" ]; then
                case "$(cat "$answer")" in
                    *updatedPermissions*) said="always allowed, from the list" ;;
                    *\"allow\"*) said="allowed, from the list" ;;
                    *) said="denied, from the list" ;;
                esac
            fi
        done
        wait 2>/dev/null; : > "$answer"
        printf "  %s\n" "$said"
        case "$said" in denied*) printf "\n"; sleep 6; continue ;; esac
        report PostToolUse
        sleep 5
        report Stop
        printf "  done (Finished)\n\n"
        sleep 8
    done'
