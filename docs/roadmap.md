# Ridge roadmap

What is planned and not yet built, as of 2026-12-14. Nearest first within
each section. The README says what Ridge does today.

## Next

- Jump between prompts, and copy the last command's output.
- A config file for font, theme and keys.
- Cmd+click on `path:line` opens the file at that line in the editor.
- An independent code review of everything since the Claude hooks work.

## Project memory for Claude Code and Codex

- Consider a hint when the project has kept decisions. Leave the text
  out of the conversation until the agent asks for it.
- Let people write a short lesson when they resolve an incident. Use
  the same review and retirement controls as kept decisions. Keep raw
  incident reports private.

## Agents plugging into Ridge

The surface is the `ridge` command (`notify`, `status`, `ask`) and the
channel behind it. Claude Code uses hooks and Codex uses its local app
server. Both feed the same tab status, answer controls and session history.

1. **Adapters for other agents.** Investigate Gemini and opencode. Use
   each agent's native events where possible. Test session identity,
   simultaneous prompts and fallback to the terminal for each adapter.
2. **A plugin surface for other people.** Third parties add what Ridge
   doesn't ship (an adapter, a status source, later perhaps a panel).
   Needs, in this order:
   - a documented, stable protocol (today the message format is internal
     and changes freely);
   - a manifest: which agent, which version, what it installs and how it
     is removed, so Ridge can install, update and uninstall anyone's
     adapter like its own;
   - more commands: read a tab's state, list tabs;
   - limits on what a plugin may do, since it runs with the user's access.

   Not before two or three adapters of our own exist: they will show what
   the manifest and protocol really need.

Open question: whether Ridge updates an installed add-on by itself or
keeps asking (it asks, as an update, since add-on version 4).

## Rough edges

- Teams: not saved across a restart; dragging a lead leaves its members
  behind; no split view of a team's terminals.

- The reopen table has no scrolling; the old "Older" card code is unused.
- Questions with more than four options go to the tab.
- No paste into the typed-answer box.
- Find is plain text only, and closes on a tab switch.
- Two Ridges at once share one saved-sessions file.
- tmux and editors started in a tab inherit `RIDGE_*`.

## Later

- Notifications to a phone when an agent needs you.
- Paste protection: a warning before pasting several lines into a shell.
- Slack links that land on the message (needs a sample link).
- Secrets vault (a proposal).
- A layered macOS icon compiled with Xcode, so the system draws it for
  each size and style (today it is drawn once by Icon Composer).
- Linux (paused).
- A side-by-side speed comparison with other terminals.
