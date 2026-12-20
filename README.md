# Ridge

A terminal for running coding agents. Start Claude Code and Codex in separate
tabs, then open **Needs You** to see which sessions are working, which have
ended a turn and which need your input. Answer a question there or jump to
the terminal to review a command.

![Ridge showing Codex and Claude Code requests side by side, a finished task and a working session](docs/screenshots/needs-you.png)

*Example sessions in Needs You. The commands, projects and usage figures are simulated.*

## Build and run

Ridge is in beta. macOS is the primary platform. Linux support is experimental.
You need [Rust 1.91 or newer](https://rustup.rs/) and Git. The agents are optional.
Install and sign in to each agent CLI separately if you want to use it.

```sh
git clone https://github.com/murtaghj/ridge.git
cd ridge
```

### Versions and updates

Run `ridge --version` to see the installed version. Ridge uses
[Semantic Versioning](https://semver.org/). Release tags have a `v` prefix,
such as `v0.5.0`. The first series is a beta. Each tag identifies a tested
source revision. Builds from `main` may also include unreleased changes.

Open the tab dropdown and choose **Updates** (or press **F1** while the
dropdown is open). Choose **Check now** to check GitHub or **Release notes**
to open the release in your browser. On macOS you can also choose
**Ridge → Check for Updates…**. Run `ridge update check` for a one-off
check from a shell. Ridge never installs an update or restarts a session.

Daily checks are on by default. Ridge waits at least a minute after
launch, then checks at most once every 24 hours across windows and
restarts. A dot on the dropdown arrow means a newer release is available.
Turn off **Check GitHub daily** to save your preference. For one launch,
set `RIDGE_UPDATE_CHECKS=0`. Private mode also skips automatic checks.
You can still check manually in either mode.

Checks request the headers of the public
[latest release](https://github.com/murtaghj/ridge/releases/latest) over
HTTPS. GitHub sees the usual network information, including your IP address.
Ridge sends no session data, credentials, installation ID or installed
version. Normal runs store the preference, last attempt time and last
known release tag in `~/.config/ridge/updates.json`.

For a source build, fetch tags with `git fetch origin --tags`, check out
the desired version with `git switch --detach v0.5.0` (substitute the tag
you want), then follow the build instructions below. Finish running jobs
and quit Ridge before replacing the app. Reopening a tab can resume a
conversation, but it cannot keep a live process running across a restart.

### Upgrading from v0.4.0

Rebuild Ridge for your platform. Existing saved runs still open as tabs.
No configuration changes or Claude add-on update are required. To try
[split panes](#split-panes), right-click a tab and choose **Join next tab
on right**. Both sessions keep running. Choose **Split right** to start
a fresh shell alongside the current session instead.

### Upgrading from v0.3.0

Rebuild Ridge using the instructions for your platform below. This release
needs no configuration changes or Claude add-on update. To try the new
[output viewer](#view-output), run `sh scripts/demo-output.sh` in a fresh
Ridge tab from this checkout. [Command blocks](#command-blocks-and-progress)
use shell markers. Enable them only if you want command history and your
shell doesn't already supply them.

### Upgrading from v0.2.0

- Accept the Claude Code add-on update to version 10 or run
  `ridge claude install` from a new Ridge tab. Start fresh conversations
  to pick up the [read-only status API](#read-only-agent-api-v1) guidance
  and the integrated Codex tool. Run `ridge doctor` to check your setup.
- **Scripts that open tabs now need a click**, even for an empty shell.
  For trusted automation opening empty shells in one folder, see
  [the launch option and its scope](#the-ridge-command). Commands always
  require review. Check the exit status when reporting from pipelines
  and background jobs. Ridge rejects calls outside the foreground process tree.
- The Codex app server no longer passes Ridge's socket settings to child
  commands. Use the integrated tools for status and project memory.
- Ridge checks GitHub daily unless you opt out in **Updates**. Updating
  the application itself is still manual.

See [Making a release](docs/releases.md) for the version and tagging process.

The update checker's TLS library builds native code with the C compiler
installed below. On targets where AWS-LC needs its CMake build, also install
CMake and a C++ compiler.

### macOS

Install the Xcode Command Line Tools if needed. To build the app with
notification support and open it, run

```sh
scripts/bundle-macos.sh
open target/Ridge.app
```

For a terminal-only development build, run `cargo run --locked --release`.
The bundle script signs the app locally.

### Fedora Linux

```sh
sudo dnf install gcc wayland-devel libxkbcommon-devel libxkbcommon-x11 fontconfig-devel openssl-devel
cargo run --locked --release
```

Ridge runs on Wayland and X11 and needs a GPU driver with Vulkan or OpenGL.

If you replace the Linux binary while Ridge is open, keep the same owner
and install it at the same resolved path. Open windows reject a replacement
that anyone can write to. Group write access is accepted only when both
files belong to your primary group. Restart Ridge after changing the
installation path or owner.

## Try it with two agents

1. On macOS, choose **Shell → New Claude Code Tab** and **Shell → New Codex Tab**.
   To answer supported Claude requests in Ridge, accept the optional add-on
   prompt or [install it from a Ridge tab](#claude-code-add-on).
2. Give each agent a task. Press **Cmd+Shift+A** to open Needs You across
   windows. Select **New & updated** to catch up on changes.
3. Press **Enter** to open the selected session or **Esc** to get back to work.
   **Cmd+Shift+P** searches tabs and shows recently used sessions.

A **Standalone** Codex tab needs answers in Codex. See [Codex](#codex) for
supported versions and how to connect. See [Shortcuts](#shortcuts) for Linux keys.

## Split panes

To put two running agents together, right-click the first tab and choose
**Join next tab on right**. To start with a fresh shell in the same folder,
choose **Split right** or **Split below**. A tab can hold up to four panes.

Each pane has its own terminal, scrollback, agent status and context meter.
Click a pane or use Option + arrows (Alt on Linux) to move focus. The wheel
scrolls under the pointer. Typing goes to the focused pane. After a jump to
a waiting session in the same window, Esc takes you back to your split.

- Drag a divider to resize. Release to apply, or press Esc to cancel.
- Press **Option+Shift+arrow** (**Alt+Shift+arrow** on Linux) to move a
  divider in the arrow's direction. Hold to keep moving. Left and right
  adjust width, up and down adjust height. In a nested split, the
  innermost matching divider moves and focus stays in the same pane.
- Drag a pane header onto another pane to swap them, or onto the tab strip
  to give that session its own tab. Drag the tab itself to move the group.
- Use the header menu to balance the panes or separate them. Zoom keeps
  the other sessions running. If the window gets too small, Ridge shows
  the focused pane until there is room for the layout again.
- The × in a pane header closes that pane. The × on the tab asks before
  closing the whole group. Reopening a saved run restores its layout,
  divider positions, focus and zoom. Reopening one session opens it alone.

## Shortcuts

| Action | macOS | Linux |
|---|---|---|
| New tab (in the current folder) | Cmd+T | Ctrl+Shift+T |
| Split right / below | Cmd+D / Cmd+Shift+D | Ctrl+Shift+D / Ctrl+Shift+E |
| Move between panes | Option + arrow | Alt + arrow |
| Resize a split | Option+Shift+arrow | Alt+Shift+arrow |
| Zoom pane / restore layout | Cmd+Enter | Ctrl+Shift+Enter |
| Reopen the last closed tab (resume Claude or open a shell in its folder) | Cmd+Shift+T | not yet |
| Reopen an earlier run's windows and tabs | Cmd+Shift+R | not yet |
| Find in the tab's text | Cmd+F | Ctrl+Shift+F |
| View recent output | Cmd+Shift+O | Ctrl+Shift+O |
| Browse command output | Cmd+Shift+K | Ctrl+Shift+K |
| Next match (older) / previous | Cmd+G / Cmd+Shift+G | Ctrl+Shift+G |
| Close focused pane or single tab | Cmd+W | Ctrl+Shift+W |
| New window | Cmd+N | Ctrl+Shift+N |
| Search open tabs | Cmd+Shift+P | Ctrl+Shift+P |
| Next / previous tab | Ctrl+Tab / Ctrl+Shift+Tab | Ctrl+Tab / Ctrl+Shift+Tab |
| Tab 1–8, last tab | Cmd+1…8, Cmd+9 | Ctrl+Shift+1…8, Ctrl+Shift+9 |
| Copy / paste | Cmd+C / Cmd+V | Ctrl+Shift+C / Ctrl+Shift+V |
| Font bigger / smaller / reset | Cmd+= / Cmd+- / Cmd+0 | Ctrl+Shift+= / - / 0 |
| Needs-you list | Cmd+Shift+A | Ctrl+Shift+A |
| Jump to the agent waiting longest | Cmd+J | Ctrl+Shift+J |

With the mouse: click a tab to switch, middle-click or × to close, drag to
reorder, drag out of the strip to tear a tab off into its own window, and
drop it on another window's strip to move it there. Escape cancels a drag.
Closing a tab or window that is running something other than the shell
asks first.

### Finding a tab

Click the down arrow just left of Keep Awake or press **Cmd+Shift+P**
(**Ctrl+Shift+P** on Linux) to search every tab in this window, including
folded team members. The arrow stays visible even with one tab open.

Type part of a tab name, agent or folder. Combine words like `codex api`
to narrow the list. Click a result or use ↑ and ↓ and press Enter.
Escape closes the list without switching tabs.

Click **Recent** or press **Tab** to see up to eight open tabs you used
most recently, newest first. Visiting a tab, typing, clicking or scrolling
in it, and answering it in Needs You all count. Background output does
not change the order. Both filters show how long ago you last used each
tab. Tabs you haven't visited have no time label. Ridge keeps this history
only while running.

With the search field empty, **Recent** highlights the last other tab
you used. Press **Enter** to jump back. Press **Tab** again to return
to **All** without losing your query.

## Agents

Ridge knows an agent by the program's name (`claude`, `codex`, `opencode`,
`gemini`, `aider`, `amp`, `cursor-agent`, `goose`, `crush`). Its tab shows
the agent's icon with a blue ring spinning around it while it works.
When a turn ends, a brief blue-grey glow and a dot beside the icon
show that the agent has paused. Background work may still be running.
Amber means the agent needs input and red means it failed. Those tabs keep their glow and dot until the status changes.
Idle tabs show the icon alone.

When agents share a Git checkout, **Needs You → All** shows a notice.
Hover over a tab to see how many agents share its checkout, or search
tabs for `shared` to find them in the current window. You can narrow the
search with a folder or agent name, for example `shared codex`.

Ridge compares the working folders of recognised agents across the windows
of this running app, including idle agents. Subfolders of the same checkout
count together. Linked worktrees and separate clones count separately.
The notice means agents can edit the same files. It doesn't detect actual
edits, change Git state or add to the request count.

The pill at the right of the tab strip has two controls.

- **Keep Awake** shows a blue cup while Ridge keeps your Mac awake during
  agent work and for two minutes afterwards. Click the cup to pin it on.
  The background turns blue. Click again to return to automatic mode.
- **Needs You** counts requests for input, open decisions and unacknowledged
  incidents across all windows. Idle turns appear without adding
  to the count. Click the inbox or number to open the panel, even at zero.

On macOS, **Shell → New Claude Code Tab** and **Shell → New Codex Tab**
start an agent in the active folder. Each CLI must be on the shell's PATH.
On macOS, Ridge can follow Claude Code and standalone Codex through
their terminal status reports (OSC 7501). When a recognized agent
reports that it needs input, open its card to answer in the tab.
The optional Claude hooks and Codex connection take priority and let
you answer directly in Needs You. When neither source is available,
Ridge estimates activity from output and watches for a terminal bell
or a desktop notification (OSC 9, 99 or 777).

### Needs You

Click the count in the tab strip to pull down a full-width view of all
windows. On wide screens, cards sit side by side. Left and Right move
within a pair. Up and Down visit every card in reading order. Enter opens
the selected session. Escape returns to the terminal.

Choose **New & updated** (**Updates** on narrow windows) or press Tab
to show cards you haven't seen in Needs You or that have changed since
you saw them. The count applies to the current view across all windows.
For example, a question you saw yesterday can still count toward the
Needs You badge even when there are zero updates. Choose **Clear filter**
or press Tab again to bring back the unchanged cards.

Ridge remembers which cards were visible when you last used the panel.
Glimpsing a card's edge leaves it unseen. Reading a card keeps it in
the filtered list for this visit. Reopening Needs You starts on **All**.
Restarting Ridge clears the comparison.

New requests, selection changes and the Review screen have a half-second
pause from the first visible frame before you can answer. You can still
navigate and type during the pause. Commands too large to review in full
open in their own tab for approval.

### Decisions and incidents

Needs You shows a preview of each reported final message. A Claude Code
Stop hook can also report counts of background tasks and scheduled jobs.
The time beside the count tells you when Claude checked. If Claude omits
the counts, Ridge leaves them out. A task may have stopped since then.

Under **Latest messages**, Ridge can highlight a direct closing question
such as “Should I go ahead and deploy this?” or a statement such as
“I'll wait for your confirmation.” A **Suggested decision** is a hint on
the message. It leaves the badge unchanged and never grants permission.
Ridge checks the end of the message locally using English rules. If an
agent asks you to choose and follows up with a brief recommendation or
explanation, Ridge can show that context beneath the question. Ridge can miss
questions and occasionally highlight a casual offer.

**Dismiss** returns that message to a plain preview. **Pin decision**
keeps only the highlighted request in Decisions. Reading or dismissing
a suggestion leaves the agent untouched.
Suggestions expire when a new turn starts. Replies start blank unless
you explicitly choose **Use as draft** on a related entry.

Use **Pin decision** on an ordinary preview to keep the message. For automatic capture,
ask the agent to finish with a line like the following, or a Markdown
list under **Open decisions**. Write each decision as a question ending in
a question mark. Ridge skips completed statements, placeholders such as
“None” and indented lists of options.

```text
DECISION: Keep legacy sign-in for one more release?
```

An open decision stays in **Decisions** even if the agent starts another
turn or the tab closes. **Record answer** saves your answer locally.
**Dismiss** moves an unwanted decision to History without answering it.
Use **Reopen** there to put it back.
**Draft reply** lets you write a message, then **Copy & open** puts it on
the clipboard and opens the matching tab. Review and paste it there.
Ridge never types a free-form reply into your shell.

Direct Codex replies are experimental. Start Ridge with
`RIDGE_CODEX_REPLIES=1` and use the integrated Codex launcher. After an
idle turn with a final message, click **Reply** or press **R** on the
selected card. **Send & record** starts a new turn in the same conversation
and records the decision after Codex accepts the message. A session change,
new turn or pending approval invalidates the reply. If delivery is uncertain,
check the tab before retrying. Ridge never retries automatically.

**Incidents** groups identical reported failures in the same session,
including Claude StopFailure events, failed Codex turns and
`ridge status failed "reason"` from scripts in their own tabs.
**Acknowledge** removes the item from the badge until the next report.
**Resolve** saves your note to **History** even if the same incident
repeats while you type. If the log can't be saved, a failed tab still
appears in Needs You and counts toward the badge. A monitor must
report a failure for Ridge to know about it.

Message previews stay in memory. The local log contains decision text,
failure reasons, tab titles, conversation identifiers, project paths, timestamps and any
answers or notes you record. It retains open items and up to 300 closed
items. Near the 4 MiB limit, Ridge removes the oldest closed items first
and reserves room to answer or dismiss open ones.
By default this is a private, unencrypted JSON file. On macOS the file is
`~/Library/Application Support/Ridge/inbox.json`. Linux uses
`~/.local/share/ridge/inbox.json`. Keep secrets out of decision and
failure text. Close all Ridge instances before removing the file to
clear the unencrypted log. Project memory has its own storage and retention.

### Project memory

**On by default, empty until you choose what to share.** In **Needs You →
History**, choose **Keep for project** on an answered decision or **Keep
lesson** on a resolved incident. If the resolution matches one recognised
fix, Ridge offers a short, editable **Suggested lesson**. It picks from
fixed sentences on this device. No text from the report or resolution
goes into the draft. For unfamiliar or ambiguous fixes the field starts
blank. Review the wording, check the project path and confirm to share.
Cancel discards the draft. Both actions require a Git
project verified when the item was recorded. An older incident without
that information stays local.

#### Search History and Memory

With **Needs You** open, press **⌘F** on macOS or **Ctrl+Shift+F** on
Linux. You can also click the search field in **History** or **Memory**.

- **History** starts with recorded answers and resolved incidents.
  Typing or applying a filter also includes open decisions and incidents,
  and current decisions and lessons from projects with memory enabled.
  Search matches questions, private notes, tab titles, project names and
  kept wording. It does not scan entire conversations.
- **Memory** searches the current project's kept wording. Use **Manage
  saved** to search saved items across projects, including disabled ones.
- Filter by type, agent and age (24 hours, 7 days or 30 days). When the
  active tab belongs to a Git project, **This project** narrows a
  cross-project search. Type another project's name to look for it.
- Exact phrases rank first. Ridge also recognises some related terms
  such as `deploy` and `rollout`, and a single spelling error in longer
  English words. Use the arrow keys to select a result and **Enter** to
  read it. **Escape** dismisses filter choices or clears the search.
  **Related** shows links and earlier versions. Going back keeps your query.

**Open tab** takes you to a live source when Ridge can identify it.
For a closed Claude or Codex conversation, **Resume** is available when
the original record and an unambiguous matching tab survive in Ridge's
recent runs. Check the saved folder, command and permission settings
before confirming. Ridge verifies the Git project again before opening
a new tab. The provider may still need you to sign in or review access.

These searches stay in the window. They never add private notes to the
agent lookup. To see what a program can retrieve for this Git project,
run `ridge decisions --query "webhook retries"` in a Ridge tab.

#### Find related work

When a question overlaps with a kept decision or lesson, Ridge previews
the strongest match on the card. Select **Related** for up to three
suggestions. **Use as draft** copies the kept wording to an editable
draft. Review it before sending or recording it. **Hide** removes a
suggestion from this visit. Neither action changes the shared entry.

Matching runs locally on words in the question and reviewed text. It can
miss synonyms or suggest an unrelated item. For example, “Disable webhook
retries” next to “Enable webhook retries” can show **Possible conflict**.
This hint adds nothing to the badge and changes no decision.

Open incidents preview one kept lesson from the same project when at
least two distinct subject words match. Common failure terms such as
“timeout” and “error” don't count. Select **Related** to read the full
lesson. Resolving the incident removes the automatic preview. Ridge
doesn't send the failure to an agent or retry anything for you.

In **Needs You → Memory**, **This project** shows the most recent lookup
from the active tab that returned results. Any program in that tab can
make a lookup. The count tells you how many entries Ridge returned.
It can't tell you whether an agent acted on them. Empty responses and
availability checks leave the count alone. Ridge keeps the count in RAM
for up to an hour and clears it on a memory change, loss of project
verification or tab closure. It saves no lookup history or query text.

#### Connect decisions and incidents

Choose **Related** on a saved record to see confirmed links, suggestions,
other records from the same identifiable session and earlier versions.
**Browse project** includes the remaining records and kept entries from
that Git project. Select **Back** or press Escape to return.

- **Link** connects two records for your own reference. Pin a suggested
  question first to give it a permanent record. **Flag conflict** marks
  two decisions for review. **Unlink** clears either connection. Check
  both items in the confirmation. Links don't grant access or change
  agent results.
- In **Memory**, start on the kept decision you want to use from now on.
  Open **Related** and select **Supersede** on the decision it replaces.
  Confirm the direction. Only the current decision remains in lookups.
- **Replace** edits the wording of one kept item. Ridge keeps up to ten
  earlier versions per item locally. **Retire** removes the kept entry,
  its versions and its links. The original private log follows its own
  retention rules. A link never keeps an expired record alive.

#### Control what agents can retrieve

In **Needs You → Memory**, turn off lookups and new saves everywhere
or just for the active tab's project. Both switches survive a restart.
Turning memory back on globally respects individual project settings.
Agents keep any text they already received. **Manage saved**
lets you retire entries even while memory is off or after moving a repo.

- Linked Git worktrees share up to 50 kept decisions and lessons in total. Separate clones
  and moved repositories start with their own empty memory and settings.
- In a Ridge tab, run `ridge decisions` for up to five recent entries
  or `ridge decisions --query "webhook retries"` to search. A matching
  phrase ranks ahead of entries with overlapping terms. Each JSON result
  includes only the current `decision` or `lesson`, provider and timestamp.
  The response is limited to 2 KiB. An empty list means there are no
  matches or access is unavailable.
- Update the Claude Code add-on to version 10 for guidance on checking
  status and looking up lessons before a retry. Both integrations suggest
  searching with two or three subject words. The agent decides whether
  to make a lookup.
  Integrated Codex can call `ridge_decisions` directly in conversations
  started with memory enabled. Start a new conversation if the tool is
  missing. Codex can remember the tool definition on resume. Standalone
  Codex cannot use it. Set `RIDGE_CODEX_MEMORY=0` to disable the tool in Ridge.
  Use the switches in **Memory** to disable all Ridge lookups.

By default, Ridge stores kept text, earlier versions, private links and settings in unencrypted
`project-memory.json` beside `inbox.json`. With encrypted storage they
live in the same SQLCipher database as the inbox. Private runs skip
project memory. Programs running in the project can use the lookup,
and returned text may enter an agent's transcript. Keep secrets out.
The project check cannot isolate programs running under your OS account.

### Encrypted storage preview

This is opt-in. Ridge can keep its decisions, incidents, answers, project memory, session
snapshots, last five layouts and saved terminal scrollback in one SQLCipher
database. The app asks for a passphrase on each launch. Keep it in your
password manager. **There is no passphrase reset.** Only one process can
open the encrypted profile at a time. Multiple windows in that process work
as usual.

Quit all Ridge windows, then run one setup command in another terminal.
Use the binary from this build, for example `target/release/ridge` after
`cargo build --release --locked`.

- `ridge storage create --import` copies the current inbox, project memory, session,
  history and scrollback for the saved plain terminal tabs into a new encrypted profile.
- `ridge storage create` starts with an empty encrypted profile. Import is
  only available during creation.
- `ridge --unlock` opens the encrypted profile from a terminal. A normal
  launch detects it too. On macOS, opening the app from Finder presents a
  secure password field. On Linux, use a terminal for unlock.
- `ridge --private` skips loading and saving the inbox, history, sessions
  and scrollback for this run, even if an encrypted profile exists.

Setup validates the copied data before activating it. **Old files, recovery
folders and previous backups remain unencrypted.** Earlier Ridge builds
still use them. Avoid running older builds during or after migration.
A failed unlock leaves the profile locked. Do not remove the database to
reset a passphrase.

Save backups to a local filesystem that supports owner-only permissions
and directory sync. For a network drive or removable storage without those
features, create the backup locally first and transfer the verified copy.
A live database copied by a sync or backup service may be incomplete.

After quitting Ridge, run `ridge storage backup /path/to/new-backup.db`.
Ridge verifies the encrypted copy before publishing it and refuses to
overwrite an existing destination. Test your backups. To restore, keep
Ridge closed, preserve the entire current `encrypted` directory separately,
then place the verified backup in a fresh, owner-only `encrypted` directory
as `ridge.db` (directory mode 0700, file mode 0600). Never reuse an old
journal or copy a backup over the active database. Leave the
`encrypted.enabled` marker in place. The parent directory is
`~/Library/Application Support/Ridge` on Mac and `~/.local/share/ridge` on Linux.
Unlock with the passphrase used for that backup. Ridge accepts an older valid
copy without detecting rollback. Check its date before restoring. Removing
both the marker and the database returns future launches to unencrypted storage.

This protects Ridge's stored records at rest. It does not isolate a running
agent or cover shell history, provider transcripts, the clipboard, the
separate budget tracker, OS logs or other applications. Notifications omit
message content in encrypted and private runs.

### Codex

Run `ridge codex` in a Ridge tab or use **Shell → New Codex Tab**. Both routes
keep the Codex terminal UI. Ridge also puts a temporary `codex` launcher
on new tabs' PATH when it finds Codex. On macOS, the launcher and its
temporary `.zshenv` live in a private folder under
`~/Library/Application Support/Ridge`. Ridge checks them before starting
each pane and skips the launcher if the files have changed. In zsh, Ridge
runs your startup files and puts the launcher first at the initial prompt.
Interactive Bash restores the launcher at its first prompt when a custom
`PROMPT_COMMAND` does not take precedence.
Hover over a Codex tab or open tab search to see its connection state.
**Connected** means Ridge has reached the local Codex server. If the
shell bypasses the launcher or the server is unavailable, the icon
turns amber and the active tab says **Standalone** when space permits.
Standalone sessions can still show activity. Answer prompts in Codex.
Use **Shell → New Codex Tab** or `ridge codex` to start through Ridge,
even after Bash, Fish or a shell plugin changes PATH.

- **Needs You** shows the command, directory and reason when available.
  Commands with elevated or unspecified sandbox access show an amber
  warning. Use **Review in tab** to approve them in Codex. Codex 0.177.3
  normally omits the access level. File changes also require review in
  Codex so you can read the diff. **Deny** declines the request, or
  cancels the turn when the card says so.
- Only a command explicitly marked for default permissions can offer
  **Allow once**. If Codex also offers a prefix, **For 1 hour** covers
  that exact command in that directory, conversation and tab. **Always
  allow** sends the displayed prefix to Codex for its own saved rule.
  A suggested prefix alone never authorizes a command.
- Choose a numbered answer or type your own when Codex offers **Other**. Several questions arrive
  one at a time. Answer in the list or the Codex tab. The first response
  wins. Secret questions, extra permissions, network access and requests
  that cannot be displayed faithfully stay in the Codex tab.
- Each session can show the latest context usage and cumulative tokens.
  When Codex reports five-hour or weekly limits, those appear separately
  from Claude's. Ridge does not estimate a dollar amount from tokens.

The integration uses a private Unix socket and the installed CLI's local
app server. Ridge enables the relay for verified Codex CLI builds
0.176.0, 0.177.3, 0.178.0 and 0.179.0. It checks Unix socket support and validates the
server’s initialization reply before opening a conversation. A different
version or an incompatible startup reply produces a warning and opens
standalone Codex. Your original arguments are preserved.
It leaves your existing shell startup files and Codex configuration alone.
The relay keeps its temporary socket and skill in Ridge’s private
directory. The Codex app server and its child commands no longer inherit
the tab’s Ridge socket. Codex can still check [tab and checkout status](#read-only-agent-api-v1),
look up project memory, send decisions and ask for approvals through the relay. The temporary
skill explains that workflow. Set `RIDGE_CODEX_SKILL=0` to skip the skill.

Use `RIDGE_CODEX=0 codex` for the standalone CLI. Noninteractive commands,
login, custom remotes, profiles, resume with explicit permission flags
and unsupported options pass through to the original CLI. Standalone
sessions can report status without providing approval controls. If the
connection fails during setup, Ridge restores the terminal and warns
before starting standalone Codex. If a conversation may already be
underway, Ridge avoids replaying the prompt and prints a resume command
when it knows the conversation ID. After exiting,
use `ridge codex resume <id>` or the standalone command Ridge prints. The temporary remote
address printed by Codex expires when the UI disconnects.

To try the features without a real agent:

```sh
SHELL=$PWD/scripts/demo-agents.sh ./target/release/ridge
```

### Answering from the list

With the Claude add-on, you can approve simple Bash and PowerShell
commands and single-file reads in Needs You. The row shows the full
command or path (`Bash: npm test -- auth`) and has buttons:

- **Allow** (`a`): yes, this once.
- **For 1 hour** (`h`) requires a session ID. It allows the same request
  in the same tab and session. Ridge checks the full command or path,
  the message and the suggested rule and label. Closing the tab ends
  the grant. Ridge leaves Claude's settings unchanged.
- **Always allow** (`s`) accepts Claude’s suggested rule or folder.
  Check where it will apply on the card. The scope can be this session,
  local or shared project settings, or user settings across all projects.
  Ridge hides this option when it cannot identify the destination.
- **Deny** (`d`): no; Claude is told you denied it and carries on.

For edits, writes, MCP tools and requests with extra execution options
such as running outside the sandbox, choose **Review in tab** to see
the full request in Claude. Multiline commands, right-to-left commands, hidden formatting
characters and requests too long to display also need review there.
You can still deny them from Needs You. Ridge only offers longer grants
when it can show their full scope.

The answer goes to that tab without you leaving the one you're in, through
Claude Code's own `PermissionRequest` hook, not typed keys. Claude's prompt
stays in the tab too: answer in either place. If you installed the add-on
before this existed, run `ridge claude install` again to add the hook.
Other kinds of ask, and other agents, still need a visit.

### Questions from Claude

With the Claude add-on installed, Needs You shows choice buttons for
questions that arrive in a background tab or while the list is open.
Click a button or press its number with the row selected. If Claude's
own picker is already visible in the terminal, answer there. Opening
Needs You afterwards cannot take the question back from Claude.

If you see only a status message, run `ridge claude status` in Ridge
on that Mac to check the add-on. Status signals alone carry no choices.

- Long choices marked **Review** open in full first. Scroll, use the
  arrows or press Page Up and Page Down. **Choose** or Enter confirms.
  **Back** or Esc returns to the list without sending anything.
- "Other…" lets you type your own answer right there: Enter sends it,
  Esc goes back to the options. Where several options can be ticked,
  what you type is added to the ticked ones.
- Switching to the tab, or clicking or typing in it, hands the question
  back to Claude's own picker as soon as its tab is in view.
- Several questions at once are asked one after the other ("1 of 2: …");
  nothing is sent to Claude until the last has its answer.
- Where several options can be ticked, clicking ticks and unticks them
  and "Done" gives the answer.
- A question with more than four options is answered in the tab.

### The `ridge` command

`ridge` is on the PATH inside every tab. Run it from the tab’s foreground
program or one of its children. A pipeline stage, a background job or a
program inside tmux or screen can fall outside that process tree. If Ridge
rejects a report or question, the command prints a reason to stderr and
exits 1. To report a build result, run `ridge` after the build finishes
in the same foreground script, as shown below.

| Command | What happens |
|---|---|
| `ridge imgcat --width 60% screenshot.png` | Show an [inline image](#inline-images) in the terminal |
| `ridge show README.md` | Open the read-only [output viewer](#view-output) |
| `ridge show --attach result.json` | Add a preview to this tab without interrupting work |
| `ridge commands` | Browse output from the last 24 marked commands |
| `ridge progress 65` | Show reported progress along the tab’s top edge |
| `ridge notify "Deploy finished"` | A notification; the tab is marked as needing you, with that text in the needs-you list |
| `ridge status working` | The tab shows the spinner |
| `ridge status done` | The tab marks the turn as ended |
| `ridge status failed "tests broke"` | The tab goes red, with the reason |
| `ridge status clear` | A plain tab again |
| `ridge ask "Ship it?" "Yes" "Not yet"` | The question, with buttons, in the needs-you list; prints the answer |
| `ridge tab name "API agent"` | Names the tab it runs in; with no name, the tab goes back to its own. `ridge tab new --name "…"` names a new one |
| `ridge tab new` | Asks you to open an empty shell. Check the folder and click **Open**. |
| `ridge tab new --dir ~/app -- npm run dev` | Asks you to run the command in a new tab in that folder. You must click **Run** to start it outside the agent sandbox. |
| `ridge tab new --team -- claude "Write the tests"` | The card shows that the new tab will join the requesting tab’s team. Adding it ends any existing team status sharing. |

For trusted scripts that open multiple empty tabs, launch Ridge from the
project folder with `ridge --allow-shell-tabs-here`. This lets any program in
that Ridge instance request empty shells in the launch folder for this run.
Shell startup files still run. Other folders require **Open** and commands
always require **Run**. You can put `--private` or `--unlock` before this
option. A successful `ridge tab new` means Ridge received the request.
You can still decline it.

```sh
ridge status working
if make release; then ridge status done; else ridge status failed "make release failed"; fi
```

`ridge ask` takes two to four options, waits up to about ten minutes and
prints the option picked (or what you typed under "Other…"). It exits
non-zero if there was no answer. Outside Ridge every command prints an
error and exits non-zero. A "working" status with no output for two
minutes goes quiet by itself.

### Read-only agent API v1

Before starting an edit, an agent can check whether another Ridge agent
is in the same Git working tree. The count is a hint. It cannot tell you
which files another agent is editing or give permission to overwrite them.

| Run inside a Ridge tab | What you get |
|---|---|
| `ridge whoami` | Your own tab ID, team role, recognised agent and activity |
| `ridge checkout status` | Whether this is a Git checkout and the number of other recognised agents in it, including idle ones across windows of this running app |
| `ridge capabilities` | Which of these reads are currently available |
| `ridge team status` | When shared, a numbered list with roles, agent types and activity. Your row is marked. |
| `ridge doctor` | Connection, Claude add-on, Codex launcher order, current Codex connection and the builds Ridge has verified. It never launches a provider. |

**Team status starts private.** Right-click the lead tab, choose
**Share team status…** and click **Share**. Programs in those tabs can
then read each other's status. The lead's menu has **Stop sharing team
status**. Sharing covers at most 32 tabs and ends on a membership change,
a detected change of foreground process or agent session, or a restart.
Reopening the team keeps its layout and starts private again.

Add `--json` at the end of any command for scripts. For example, running
`ridge checkout status --json` in a checkout with one other agent gives

```json
{"version":1,"operation":"checkout_status","in_checkout":true,"other_agents":1}
```

The `state` field can be `shell`, `working`, `idle`, `needs_input` or
`failed`. An idle turn can still have background work running.
The `role` field is `solo`, `lead` or `member`.

A private team returns `{"version":1,"operation":"error","error":"team_private"}`.
The CLI exits 0 on success, 1 when denied or unavailable, and 2 for invalid
arguments. Outside Ridge, `doctor` still reports local setup and exits 1.
Integrated Codex has one read-only `ridge_status` tool for these queries
in new conversations. Its `doctor` query reports only the live Codex link.
Claude Code uses the CLI. Use a fresh tab if a tool is missing after an update.

Ridge checks the calling executable and its relationship to the tab's
foreground process. These queries take no target ID or path and allow
eight reads per tab per second. They never return another tab's ID, title,
prompt, output, command, file paths or conversation ID. They cannot send
keys, grant access or answer prompts. Agent permission flags cannot enable
sharing. These limits apply to the Ridge API. Programs running under the
same OS account may still have access to shared files and other resources.

### Teams

An agent that opens tabs with `--team` leads a team, and Ridge keeps the
team together:

- Its tabs sit right after the lead's inside one outlined band, underlined
  in the colour of what the team most needs (amber: someone needs you).
- The lead's tab carries a chip: `1 of 3` when one of three needs you,
  otherwise the number of members. Click it to fold the team into the
  lead's tab, which then shows a dot per member; click again to unfold.
  Going to a folded-away member unfolds its team.
- Point at a folded team's dots for the list of members and their states;
  click one to go there.
- Right-click a team tab and choose **Show team side by side** to see up
  to four of its terminals in one tab. Additional members keep their tabs.
  Separating the panes keeps team membership intact.
- Right-click a tab for Go to lead, Leave team, Fold team and Close.
- Closing a lead asks: "Close all" or "Lead only" (its members carry on
  as ordinary tabs).
- The needs-you list keeps a team's rows together under its lead's title.

A team has one lead: a tab a member opens with `--team` joins the same
team. Reopening a saved window or run restores the teams and which ones
were folded. Reopening a single tab brings it back on its own. Dragging
a lead still leaves its members behind.

Claude Code learns these from a skill (`~/.claude/skills/ridge/`) that
the add-on installs and `ridge claude uninstall` removes. A skill of the
same name that you wrote yourself is left alone.

### View output

![Ridge showing a sample checkout report with a checklist, table and flowchart](docs/screenshots/output.png)

Try `sh scripts/demo-output.sh` from the repository in a fresh Ridge tab.
It opens a sample report. Press **→** to browse its patch, test results,
chart, JSON and image comparison. To preview your own work, open a file
or pipe a command into `ridge show`.

```sh
ridge show README.md
git diff --no-color | ridge show --diff
ridge show response.json
ridge show screenshot.png
ridge show --compare before.png after.png
ridge show flow.mmd
ridge show --tests test.log
printf 'Checkout,240\nPayment,182\nRetry,390\n' | ridge show --chart
```

Press **Cmd+Shift+O** (**Ctrl+Shift+O** on Linux) to reopen recent output.
In **Needs You**, select a session and press **O** or click **Output** where
there’s room. The viewer can also show the selected message in Markdown.
Use **← / →** to change pages, **↑ / ↓** to move between sections, **Enter**
to expand or collapse, **S** to switch to source and **Esc** to return.
Click an inline image to enlarge it. Use **+**, **−** or the wheel to zoom,
drag to pan, and press **0** to fit. Comparisons use the same zoom for both.

| Format | Supported input |
|---|---|
| `--markdown` | Headings, lists, tasks, tables, fenced code and flowcharts |
| `--diff` | Git or unified patches with collapsible file sections and line counts |
| `--json` | Expandable objects and arrays |
| `--mermaid` | Acyclic `flowchart` or `graph` diagrams with TD, TB or LR direction, named nodes and `-->` arrows. Unsupported diagrams show as source. |
| `--tests` | Individual Cargo, verbose pytest, Go and TAP result lines. Click a recognised `file:line` in a failure to inspect nearby lines inside the tab’s folder. |
| `--chart` | Up to 500 label and number pairs, one per line separated by a comma or tab, or a flat JSON object with numeric values |
| `--image` | PNG, JPEG, WebP and GIF previews |
| `--text` | Plain text with terminal escapes removed |

Use `-` for stdin. File extensions and common text signatures select a
format automatically. Use a flag to override detection. Text must be UTF-8
and fit in 512 KiB and 12,000 lines. **Source** shows the text after terminal
controls are removed. The viewer never runs scripts, fetches remote images,
applies patches or answers permission prompts.

**For agents and scripts** with access to the tab’s Ridge socket, use
`ridge show --attach <file>` to send a preview without opening the viewer.
Ridge verifies the sending executable and foreground process tree. Captured
stdout also defaults to attachment. Ridge keeps up to eight recent previews
in memory per tab, subject to a 32 MiB budget. Earlier turns can appear on
previous pages. Closing the tab clears its history.

Ridge’s Codex relay keeps socket credentials out of agent subprocesses.
For Codex, open the session message with **O** in **Needs You**, or ask
Codex to save the report and run `ridge show report.md` in a shell tab.

### Command blocks and progress

Ridge recognises OSC 133 command boundaries. If your shell doesn't already
emit them, run the matching command once in an interactive tab.

```sh
source <(ridge shell-integration zsh)   # Zsh
source <(ridge shell-integration bash)  # Bash
```

Run a couple of commands, then use **Cmd+Shift+K** (**Ctrl+Shift+K** on Linux)
or `ridge commands`. Select a block to fold it or copy its output. The
last 24 blocks stay in memory in that tab. Each keeps up to 32 KiB of
displayed command and output bytes. Line editing, progress redraws and
full-screen applications can make the plain text incomplete.

Tools can report [OSC 9;4 progress](https://ghostty.org/docs/vt/osc/conemu)
or print it with `ridge progress 65`, `busy`, `pause`, `error` or `clear`.
Progress shows above the tab title. A command-end marker clears it.
The bar below the title still means context usage.

### Inline images

Run this in a Ridge shell to see a screenshot alongside the command that
produced it. It scrolls with the surrounding output.

```sh
ridge imgcat --width 60% screenshot.png
ridge image --width 24 - < logo.webp
```

`image` is an alias for `imgcat`. Use a filename or `-` for standard input.
Width accepts columns (`24`), pixels (`640px`), a share of the tab (`60%`)
or `auto` (the default). Large images shrink to fit. PNG, JPEG, WebP and
GIF are supported, with the first frame shown for animations. The limits
are 8 MiB per file, 8192 pixels per side and 16 megapixels.

Other programs can send the single-part
[iTerm2 inline image sequence](https://iterm2.com/documentation-images.html)
(`OSC 1337 File` with `inline=1`). The output must reach the terminal.
If an agent captures command output, run the command in a shell tab.
Ridge ignores download requests and never fetches a URL or opens a path
from this sequence. Previews stay in memory, up to 32 images or 24 MiB
per tab. Older previews expire and saved text history omits the images.

### Dropping files

Drag a file or folder from Finder onto a Ridge window and its full path
is typed at the cursor of the tab in view, followed by a space. Paths
with spaces or other characters a shell would act on are quoted. Nothing
is run: it is typed as a paste, for you (or the agent) to use.

### Find

Cmd+F opens a find bar at the top right. Type, and every match in the
tab is highlighted, scrollback included, with the newest one current and
a count beside the query ("3 of 12"). Enter (or Cmd+G) steps to the
match before, Shift+Enter (Cmd+Shift+G) to the one after, going round at
the ends; the view scrolls to it. Lowercase matches any case; a capital
letter asks for exactly that case. Cmd+V pastes into the bar. Esc closes
it. The search is plain text, of up to the newest 1000 matches, and
follows new output as it arrives.

### Links and paths

Hold Cmd (Ctrl on Linux) and point at a web address or a file path in the
terminal: it is underlined, and a click opens it with the system's default
for it (your browser, your editor, Finder for a folder).

- Paths can be absolute, `~/…`, or relative to the tab's folder, with or
  without a trailing `:line:column` (as compilers print them). Only paths
  that exist become links, so ordinary words don't.
- Links a program marks itself (OSC 8) work too.
- Only `http`, `https` and `file` addresses are opened.

### Usage

With the Claude Code add-on, the bar under each agent tab shows how full
its context window is. It turns amber at 80%. Needs You shows the same
percentage in the session row and keeps account usage visible while
you filter cards.

- **Subscription limits** show the 5-hour and weekly percentages and resets.
- **Personal spend limits** appear when Claude Code reports a
  [spend limit](https://code.claude.com/docs/en/statusline#spend-limit-fields).
  Ridge uses the reported percentage and reset time. When available it
  also shows the period, estimated dollars used, limit and balance. The
  dollar estimate can lag behind the percentage.
- **Open tabs** shows the sum of current session estimates when no limit
  is available. Closing a tab removes its cost from this figure.

#### Monthly Claude budget

Some Enterprise accounts only report session costs to Claude Code.
For an optional local estimate, take your personal monthly limit and
current spend from [Claude Settings → Usage](https://claude.ai/settings/usage).
For example, if your limit is $10,000 and you've used $6,200 this month, run
the following in a Ridge tab.

```sh
ridge claude budget 10000 --spent 6200
```

Use your own figures in USD. Each Claude configuration directory has its
own estimate. If tabs use different directories, Needs You hides the local
estimate. Run `ridge claude budget` in the relevant profile to check it.
Use `ridge claude budget 8000` to change the limit while keeping the estimate,
or `ridge claude budget off` to delete it. Set `--spent` again to resync.

**Ridge est.** counts increases in Claude Code's estimated session cost
after each session's first report in Ridge on this device. It misses
activity elsewhere and can differ from billed usage. It resets on the
first day of each month at 00:00 UTC. A current spend limit reported by
Claude takes priority. Check Claude Settings for your account total.

The add-on runs before any existing status line command. Uninstalling
the add-on restores that command.

### Claude Code add-on

Claude Code can report activity without the add-on. Install it to see
request details, answer supported prompts in Needs You and track usage.

The first time Ridge sees `claude` running it offers to install the add-on.
From a shell:

    ridge claude install     # add Ridge's hooks to ~/.claude/settings.json
    ridge claude status
    ridge claude uninstall   # remove them; everything else is untouched

On macOS, Ridge keeps the hook socket in a private folder under
`~/Library/Application Support/Ridge` (or `~/.ridge-run` for long home paths).
On macOS and Linux the hook checks that it reached the Ridge process
that opened the tab. Ridge checks that the sender belongs to that
tab's foreground process tree. This includes children run by the agent,
so review the command and scope on every permission card.
If the check fails, you can still answer in Claude.

Installing adds one hook per event (`UserPromptSubmit`, `PreToolUse`,
`PostToolUse`, `PermissionRequest`, `Notification`, `Stop`, `StopFailure`, `SessionEnd`), each running
`[ -z "$RIDGE_SOCKET" ] || [ ! -x "$RIDGE_BIN" ] || "$RIDGE_BIN" hook || true`:
nothing outside Ridge, and never an error in Claude. Your
settings as they were are kept in `settings.json.ridge-backup`. It takes
effect the next time Claude Code starts. To be offered it again after "Not
now", delete `~/.config/ridge/claude-addon-declined`.

### Reopening where you left off

The file paths and recovery folders below apply to default storage.
[Encrypted storage](#encrypted-storage-preview) keeps this state in its database.

Ridge keeps a snapshot of what is open (`~/.config/ridge/sessions.json`):
every window, its tabs in order, each tab's folder, and what was running in
it. Bring it back whenever you want with **Cmd+Shift+R** (Shell > Reopen
Earlier Windows…). Ridge only offers by itself when the last run did not
quit cleanly: it crashed, was killed, or the computer went down under it.
Reopening brings it all back:

- **Claude** tabs use `claude --resume <id>` when the add-on reports an ID
  or the launch command identifies a specific conversation. Otherwise
  `claude --continue` picks the latest conversation in the folder.
  **Cmd+Shift+T** also resumes a Claude tab you just closed.
- **Codex** tabs reopen the saved thread with `codex resume <id>`.
  Snapshots without an ID open the picker,
  so two tabs in the same folder cannot silently restore the same thread.
- **Other tabs** reopen in their folder with their earlier text shown dimmed
  above the new prompt (the last 2000 lines, kept privately in
  `~/.config/ridge/scrollback/`). If a program was running (`npm run dev`,
  `ssh host`), its command is typed at the prompt but not run: press Enter
  if you want it again.
- opencode and Gemini tabs get their resume command typed but not run.

Ridge saves Claude launch settings separately for each tab, including
`--dangerously-skip-permissions`, `--allow-dangerously-skip-permissions`,
`--permission-mode`, model, effort, named agent and supported tool rules.
The history list marks bypass tabs. If Claude reports that you switched
out of bypass, Ridge prepares the changed mode for review. A hook alone
cannot turn bypass on. Older snapshots have no saved flags.

Ridge leaves the command for you to review if permissions could carry
over to another conversation without a known ID, if the reported mode
differs from the launch settings, or if custom settings or tool rules
couldn't be restored. It skips elevated restores and Claude's
`--continue` when the original folder is missing. Ridge never replays the
original prompt, inline agent definitions or settings files.

Windows go back where they were, unless that display is gone. Only the
card's buttons answer it. "Not now" loses nothing: the last five runs are
kept (`~/.config/ridge/history.json`), and Cmd+Shift+R lists them, newest
first: each run with its date and, under it, every tab it had (what it
was, its folder, and what an agent said it was doing). Choose a run to
reopen all of it, or a single tab to reopen just that one in the current
window: click, or arrow keys and Enter. Esc closes the list. Plain tabs come back with their
earlier text only after a crash; reopened on demand, they come back in
their folder without it.

If a session or history file is damaged, Ridge saves the original in a
`recovery-…` folder under `~/.config/ridge/`. A damaged session's folder
also holds the previous scrollback. Try **Cmd+Shift+R** for earlier runs.
If Ridge cannot protect the previous session, it pauses saving and shows
a notice. Check disk space and folder permissions. Temporary write
failures are retried automatically.

### Notifications (macOS)

macOS only delivers notifications for an app bundle, so a bare
`cargo run` posts none. Build and open the bundle instead:

```sh
scripts/bundle-macos.sh && open target/Ridge.app
```

Ridge notifies only for a tab you can't see (another tab, or another app in
front). Clicking the notification goes to that tab.

## Checking an agent build

On macOS, `scripts/check-beta.sh --codex --load --seconds 2` adds the
installed Codex CLI and the 5, 10, 25 and 50 pane load checks to the
regular tests. The Codex check uses a disposable home, a loopback model
fixture and Ridge's real Needs You keyboard actions. It answers a question,
denies command and file requests, answers a second question in the Codex
terminal and resumes the first conversation.
The test requires Python 3 and a compatible Codex CLI on PATH.

## Docs

- [Architecture rule for contributors](AGENTS.md) explains how to keep shared behavior in Rust and isolate native APIs.
- [Testing Ridge](docs/beta-checks.md) covers the test suite, load checks and manual checks.
- [Agent notes](docs/agent-notes.md) describe how different agents use the terminal.
- [Performance baseline](docs/perf.md) records early measurements.

## License

Ridge is available under your choice of the [MIT License](LICENSE-MIT)
or the [Apache License, Version 2.0](LICENSE-APACHE).

See [NOTICE](NOTICE) for third-party credits and licence terms. The bundled
JetBrains Mono font files use the [SIL Open Font License 1.1](assets/fonts/OFL.txt).
