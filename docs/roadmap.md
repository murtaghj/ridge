# Ridge roadmap

What is planned and not yet built, as of 2026-12-17. Nearest first within
each section. The README says what Ridge does today.

## Next

- Jump between prompts, and copy the last command's output.
- A config file for font, theme and keys.
- Cmd+click on `path:line` opens the file at that line in the editor.
- An independent code review of everything since the Claude hooks work.

## Project memory for Claude Code and Codex

- Check whether Related helps people reuse decisions across sessions
  and how often the suggested matches are irrelevant.
- Consider a graph view if following confirmed links becomes hard in
  the list. Keep guesses about which session changed a file out of it.

## Agents plugging into Ridge

The `ridge` command supports reports, questions and the
[read-only agent API](../README.md#read-only-agent-api-v1).
Claude Code uses hooks and Codex uses its local app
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
   - keep status scoped to the caller, the checkout count and teams
     the user explicitly shared;
   - limits on what a plugin may do, since it runs with the user's access.

   Not before two or three adapters of our own exist: they will show what
   the manifest and protocol really need.

Open question: whether Ridge updates an installed add-on by itself or
keeps asking (it asks, as an update, since add-on version 4).

## Rough edges

- A split tab can hold up to four live terminals with individual headers.
  Moving the tab to another window moves those panes together. Team
  membership is window-local, so a team spanning additional tabs can
  separate when some of its members move to another window.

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
