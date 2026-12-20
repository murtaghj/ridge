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

The macOS team check launches Ridge through a symlink and verifies status
and privacy across tabs. On Linux, install Xvfb, xauth, the X11 keyboard
library (`libxkbcommon-x11-dev` on Ubuntu or `libxkbcommon-x11` on Fedora)
and a Vulkan driver such as Mesa's software driver.

```sh
cargo build --locked --bin ridge
xvfb-run -a python3 scripts/smoke-linux.py target/debug/ridge
```

This opens a temporary Ridge window and replaces a disposable copy of the
executable while the first tab is running. The existing tab and a new team
member must both be able to read their own status. A separate copy at a
different path must be refused.

## Check inline images

Run these from the checkout in a shell tab of the build under test.

```sh
ridge imgcat --width 60% docs/screenshots/needs-you.png
ridge image --width 10 - < assets/RidgeAbout.png
printf 'Output %s\n' {1..40}
```

Check that the screenshot keeps its proportions and that the logo's
transparent corners show the terminal background. Scroll up, switch tabs
and resize the window. The previews should move with the text and stay
below the tab strip. Opening Needs You should cover the preview.

## Check rich output

1. From the checkout in a fresh tab, run `sh scripts/demo-output.sh`.
   Check the Markdown table and both labelled branches of the flowchart.
   Press **S** twice to inspect the underlying source and return.
2. Press **→** for each remaining page. Fold the diff, expand the failed
   test and check the four bars. Expand the JSON. On the final page,
   zoom and drag the two images together, then press **0** to fit.
3. Press **Esc**. Run `ridge ask "Sample question" "Now" "Later"` and
   open Needs You. Select that question, press **O**, then **1**, then
   **Esc**. Both options should still be waiting for a deliberate answer.
4. Click an inline image and inspect it at 125% zoom. Close it and run
   `ridge progress 65` followed by `ridge progress clear`. Check the top
   edge of the tab. With shell markers enabled, combine the first command
   with `sleep 3` on the same line to see the bar before the prompt returns.
5. Enable [shell markers](../README.md#command-blocks-and-progress) in a
   disposable tab. Run `printf 'sample\n'` and `false` separately. Open
   `ridge commands`, verify the failed exit status, and check you can
   expand the previous block to see the word “sample”.

## Check split panes

Use a disposable profile for the restart check. These steps use the
[platform shortcuts](../README.md#shortcuts) and local commands.

1. Split right, split below, move left and split below again. In each
   terminal run `echo "$RIDGE_PANE"` and `stty size`. Confirm four distinct
   IDs and one tab. Try adding a fifth pane. The original four must stay
   open. Shrink and enlarge the window and check the same IDs again.
2. Start `cat` in one pane and leave a draft there. In a second run
   `ridge ask "Which layouts?" "Laptop" "All sizes"`. In a third run
   `ridge status failed "Layout test failed"`. Check the amber question
   and red failure together. Answer in Needs You. The answer must appear
   only in the asking shell. The failure should remain visible.
3. Focus the bottom-left pane. Press Option+Shift+Up (Alt+Shift+Up on
   Linux). Only the left column should change height. Press the opposite
   arrow with the same modifiers to restore the original split. Hold
   Option+Shift+Right to widen the column until the minimum size stops it.
   Check that the draft and focus stay put.
4. Drag a divider, press Esc before releasing and check the original
   sizes. Repeat without Esc and confirm the new sizes. Drag a pane
   header onto a sibling, then onto the tab strip. Move the remaining
   split to its own window and back. Check the draft and IDs again.
5. Zoom one pane, quit and reopen the saved run. Check focus, zoom,
   names and proportions after restoring the grid. Close the tab with
   its ×. Check the pane count, press Enter and verify the card stays
   up. Cancel and close just one pane using its header.
6. With a team, choose **Show team side by side**, then **Return to
   separate tabs**. Verify the original roles with `ridge whoami --json`.

## Check teams and shared checkouts

1. In a disposable profile, open a shell and run `ridge tab new --team
   --name Review`. Open a second member from Review. Fold the team from
   the lead, quit, start Ridge again and reopen the whole run. Check the
   lead still has two members, the team is folded and choosing Review in
   tab search unfolds it. Reopening just Review should give one tab.
2. Start agents in the root and a subfolder of one checkout, then a third
   in a linked worktree. Move one of the first two tabs to another window.
   Check that **Needs You → All** counts two agents sharing the checkout,
   that the badge is unchanged and that searching tabs for `shared` finds
   the affected tab in each window. Exit the second agent. Check that the
   notice and both tab labels clear.
3. To inspect the panel without live agents, run the renderer with
   `RIDGE_SNAPSHOT_INBOX=shared target/release/examples/strip_snapshot /tmp/ridge-shared.png 1100 3 - agents`.

## Check status permissions

1. Create a team using `ridge tab new --team --name Review`. In each
   tab, run `ridge whoami --json`, `ridge capabilities --json` and
   `ridge team status --json`. Expect one lead, one member, team status
   disabled and a `team_private` error. An unrelated tab gets `no_team`.
2. Right-click the lead and choose **Share team status…**. Enter must
   do nothing. Escape must dismiss it. Open it again and click **Share**.
   Both tabs should see two roles and only their own row marked `you`.
   Check that the title Review and other tab IDs never appear.
3. Choose **Stop sharing team status** on the lead and repeat the reads.
   Repeat after sharing and adding another member, replacing an agent,
   switching conversations and reopening the team. Check for a fresh
   refusal each time. No CLI flags can turn sharing on.
4. Inspect the confirmation without granting access by running
   `RIDGE_SNAPSHOT_TEAM=open RIDGE_SNAPSHOT_CARD=share target/release/examples/strip_snapshot /tmp/ridge-share.png 820 4 - card`.

With Claude Code on PATH, `python3 scripts/smoke-macos.py --claude`
adds a real CLI test to the macOS checks. It starts Claude with `--bare`,
a temporary home, a dummy key and a loopback model that requests only
`ridge whoami --json` and `ridge team status --json`. It checks the
first read of a quiet agent and the denial of private team status.

## Check the Needs You badge

1. In a disposable home, run `ridge status failed "staging timed out"`
   from a Ridge tab. Check for a single incident and a badge of one.
   Acknowledge it and check that the badge clears.
2. Repeat the command from that tab. The count should return to one.
   Start a resolution and repeat the report while the editor is open.
   Save the note and check that History shows one incident with three reports.
3. Pin a decision, dismiss it and reopen it from History. Check that it
   returns to Decisions and that dismissal never creates a project answer.
4. In a **fresh test home only**, start Ridge with invalid JSON in the
   inbox file. Report a failure and check that it still appears in the
   badge and list. Move the test file aside. After the retry, the same
   failure should appear once with **Acknowledge** and **Resolve**.

## Check for updates

In an isolated home, open the tab dropdown and select **Updates**.
Turn off **Check GitHub daily**, restart and confirm that it stays off.
Use **Check now** and compare the result with `ridge update check`.
Both should point to the same GitHub release. Repeat offline and check
that an error appears in the panel and that the terminal remains usable.
In a private run, the switch should be unavailable and a manual check
should leave `~/.config/ridge/updates.json` unchanged.

To simulate a newer release, quit the test app, set `latest` in its
temporary `updates.json` to a higher stable tag and leave `paused` true.
Reopen Ridge. Expect a dot at the tab dropdown and **Update available**
in the menu. Check again against GitHub to clear the simulated version.

## Check related decisions and lessons

Use a disposable Git project and open two sessions. Answer a decision
and keep “Enable webhook retries” from History. Resolve a test incident.
Select **Keep lesson**, check the draft is blank and save “Check webhook
signatures before retrying delivery”. In the other tab, run
`ridge decisions --query webhook`. Check the response includes both
reviewed items and excludes the private resolution and question.

Have the other session ask “Should I disable webhook retries?” Open
**Related** and choose **Use as draft**. Check that it opens the original
question with an editable draft. Cancel it. Pin and answer the question,
then keep “Disable webhook retries”. From this newer decision flag a
conflict with the old one and link the lesson. Supersede the older
decision. Check the link and earlier version survive a restart, only the
current answer and lesson appear in lookups, and turning memory off
removes the matches. Repeat in an encrypted profile.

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
The suite exercises a checkout lookup through the status tool and a
private team refusal after resume, as well as memory on, off and resumed.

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

## Verify project memory with both agents

Run `cargo test --locked --test project_memory`. With the supported Codex
CLI installed, also run
`cargo test --locked --test codex actual_codex -- --ignored --nocapture`.
This uses the installed terminal client, a temporary home and a local
scripted model.

For a native check, use an isolated profile and disposable text. Repeat
with an encrypted profile.

1. Start integrated Codex in a Git repository and Claude Code in a linked
   worktree. Record an answer to a Codex decision. Check that both agents
   see an empty result before you choose **Keep for project** in History.
2. Edit the answer before confirming. Ask Claude to run `ridge decisions`
   and Codex to call `ridge_decisions`. Check each tool result directly.
   Both should contain the edited answer. A separate clone should see
   an empty list.
3. In **Needs You → Memory**, switch off this project. Repeat the lookups
   in the same sessions. Both must return `[]`. Re-enable the project,
   check the answer is back and repeat with the global switch.
4. Restart with both switches off. Enable memory globally and check the
   project stays off. Enable it too. Replace the decision and verify only
   the replacement appears. Check `ridge --private` returns no entries.
5. Turn memory off. Use **Manage saved** to retire the decision. Re-enable
   memory and verify the result is empty and the original History answer
   remains.

### Check whether incident lessons help

1. Resolve a test incident with “Added a row count check against the
   manifest. Private trace TEST-42.” Open **Keep lesson** in History.
   Check the proposed sentence contains no trace, then cancel and verify
   that the lookup is still empty. Reopen it, edit and confirm.
2. Run `ridge decisions --query "row count"` in the same project. Check
   the edited sentence, the count in **Memory → This project**, and the
   absence of the private trace. No count should appear in a fresh tab.
   Disable memory for this project and check the original count clears.
3. Re-enable memory. Report “Export manifest mismatch” and “Manifest
   connection error” as failures. Only the first should preview the lesson.
   Resolving it should remove the preview.

For a week of normal use, tally suggestions shown and hidden, drafts
kept as written or edited, and concrete repeats avoided. Count a repeat
only when you saw a lesson prevent a redundant question or failed retry.
Keep the tally locally without recording queries or incident details.
Aim for at least three avoided repeats and fewer than one in three
suggestions hidden. With too few examples, extend the trial.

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
