#!/bin/bash
# A stand-in "shell" for trying Ridge's agent features without real agents.
# Run Ridge with SHELL pointing here: each new tab plays the next role.
#
#   SHELL=$PWD/scripts/demo-agents.sh ./target/release/ridge
#
# Tab 1: "claude" works, then asks a question; any key answers it and it
#        works again, forever.
# Tab 2: "codex" works without stopping.
# Tab 3: "claude" works for a while, then rings the bell.
# Later tabs repeat the three roles.
counter="${TMPDIR:-/tmp}/ridge-demo-count"
n=$(cat "$counter" 2>/dev/null || echo 0)
echo $((n + 1)) > "$counter"

work() { # seconds
    for _ in $(seq "$1"); do printf 'editing src/auth.rs ... ok\n'; sleep 1; done
}
export -f work

case $((n % 3)) in
0) exec -a claude bash -c '
    printf "\033]2;Fix the login redirect\007"
    while :; do
        work 6
        printf "\033]9;Allow edit to auth.rs?\007"
        printf "\nAllow edit to auth.rs? Press any key to answer. "
        read -rsn1
        printf "\n"
    done' ;;
1) exec -a codex bash -c '
    printf "\033]2;Add signup tests\007"
    while :; do work 60; done' ;;
2) exec -a claude bash -c '
    printf "\033]2;Refactor the strip\007"
    work 12
    printf "\007\nDone. Waiting for you.\n"
    read -rsn1
    exec bash -c "sleep 100000"' ;;
esac
