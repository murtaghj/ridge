# Testing Ridge as an agent terminal

From the repository root, run `cargo test --locked` to fetch dependencies
and run the standard suite. On macOS with Python 3 and Clippy installed,
the following commands also build and exercise the app in temporary homes.

```sh
scripts/check-beta.sh
scripts/check-beta.sh --load --seconds 4
```

The second command includes the first set of checks. Both use disposable
homes, unset inherited Ridge connection variables and open temporary QA
windows. The script runs the Rust suite, strict Clippy and a release
build before launching Ridge with local stand-ins. It verifies the
scratch socket before each CLI call. It never needs live agents, personal
sessions, accessibility permissions or a clipboard. It exits after the
checks and leaves no background watcher.

## Exercise encrypted storage

For the isolated command-line checks on macOS or Linux, build the binary and
run the storage test from the repository root.

```sh
cargo build --locked --bin ridge
python3 scripts/smoke-storage.py target/debug/ridge
```

The script uses a fresh home and a controlling pseudoterminal. It checks
that echo is disabled, interrupts an import, retries it, rejects duplicate
creation, tries a bad passphrase and a launch without a terminal, and
compares a verified backup with the original. The Rust tests also kill a
writer inside a transaction and reopen the database, check rollback on
failed writes and exercise a restore into an empty directory.

For hands-on Finder testing, use a separate macOS test account or a test
bundle that enforces its own temporary home on every launch. A tool that
attaches to an application can relaunch it after Quit without the environment
from the original terminal. Never create a profile in a personal test run.
Use a synthetic incident, quit, enter a wrong passphrase, unlock, and check
the incident appears once in **Needs You**. Repeat after a crash with
two tabs. Restore and crash once more to check that each tab gets its own
scrollback. Check that private mode leaves both profiles unchanged.

## Test the installed Codex CLI

With Codex CLI on PATH, include the interactive test by putting
`--codex` first. The fast version runs just that test.

```sh
scripts/check-beta.sh --codex --load --seconds 2
cargo test --locked --offline --test codex actual_codex -- --ignored --nocapture
```

The test starts Codex in a pseudo-terminal with a new home, file-based
credential storage and a loopback model. Ridge answers a question and
denies a command and file change through the same key handling as the
Needs You list. A second question is answered in the native Codex UI.
Each run checks session identity, token reporting and the temporary skill.
The last run resumes the first conversation in the same directory.

Use a separate sandbox account for any live subscription checks. The
local model test cannot verify a provider's account limits. The regular
suite tests their parsing, reset times and separation from Claude usage
with fixtures.

## What should stay true

- An old click, draft or approval cannot answer a replacement question,
  even if the wording is identical. A failed socket write cannot create
  an hour-long approval. The script sees its complete answer, including
  Unicode. A disconnected caller produces a visible failure for `ridge ask`.
- A numbered option must be fully visible to respond. When its text
  is shortened, both click and number open **Review**. Back cancels.
  Enter or Choose confirms that option. An obscured editor must come
  into view before Enter can submit.
- With 30 agents, all 150 controls stay reachable in windows 300, 350,
  400 and 450 points high, with and without plan meters.
- Startup preserves a broken session and scrollback, saves the previous
  named tabs before replacing their snapshot, retains readable history
  and retries failed writes without user input.
- Under `--load`, 5, 10, 25 and 50 tabs each spend time idle, printing
  local output and waiting for answers. Cancelling the questions releases
  every caller. The final saved window contains 50 tabs.

CPU is sampled for the verified Ridge process as a percentage of one
core. RSS is a point-in-time reading of that process. The waiting sample
has the list closed. Exercise the open list separately with the layout
tests and native checks. Treat short timing samples as diagnostics.

## See the cards at a narrow width

After the release build, render the app's chrome with the offscreen GPU
example. The height variable sets the space below the 46-point strip.

```sh
out=$(mktemp -d /tmp/ridge-cards.XXXXXXXX)
for fixture in permission wide failed options review codex; do
  RIDGE_SNAPSHOT_ASK="$fixture" RIDGE_SNAPSHOT_H=404 \
    target/release/examples/strip_snapshot "$out/$fixture.png" 320 2 - agents
done
echo "$out"
```

Look for four complete permission buttons, a legible delivery warning, wrapped
Japanese and Latin labels, and the middle of a long option in Review.
The line count, arrow state and bottom buttons should agree after paging.

## Native checks before wider distribution

Use a disposable macOS account or an isolated test window with inert
programs. Only use disposable text.

1. In one tab, record input with an inert program. Open a question
   from a second tab. Try Cmd+V and Edit → Paste in Other and with no
   editor. Only the editor should receive text. Close the list and
   check that ordinary terminal paste works again.
2. With a short window and a tall card, click partly visible options.
   They must do nothing. Reveal the whole option, inspect long text,
   cancel, reopen and choose. Replace the question during the review.
   No action from the old question should apply to the new one.
3. With 15 similar tabs, select the first, middle and last in turn.
   Labels should remain distinct. Check that a tooltip disappears
   on click, key press, window blur and pointer exit.
4. Check trackpad scrolling and move the window between screens with
   different scale factors. Recheck the highlighted row and click targets.

## Update the README screenshot

Use the release example built by the checks above. The renderer uses
sample data and does not open a live agent session.

```sh
RIDGE_SNAPSHOT_ASK=codex RIDGE_SNAPSHOT_H=712 RIDGE_SNAPSHOT_ACTIVE=3 \
  target/release/examples/strip_snapshot docs/screenshots/needs-you.png 1230 4 - agents
```
