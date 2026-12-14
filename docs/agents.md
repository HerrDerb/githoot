# Agents

**The one thing GitHoot does that is not reading.** Everywhere else it polls your portals (GitHub,
GitLab), draws an icon and opens a page. Here it starts a coding agent for each pull request that
needs you: it creates a git branch and a worktree, opens a terminal in your agent workspace of choice
(the **client**), and hands the agent its prompt. That is a different kind of program, so it is off
by default and a typo leaves it off.

It is part of GitHoot, with its own **Agents** page in the settings. It used to be the *Herdr
dispatcher*, an integration; see [Upgrading from the Herdr dispatcher](#upgrading-from-the-herdr-dispatcher-34x).

**It is experimental**, and says so on its page. It may miss a pull
request or fail to start an agent. When it does, [its log](#its-log) says what it did and why, and the
page lists each pull request with what happened to it.

## What it does, each pass

After every poll, and at least every thirty seconds, for each bar GitHoot is watching and the
Agents is switched on for (all but **approved**, by default; see [Settings](#settings)):

1. Take the bar from GitHoot's own poll. **A bar GitHoot has no confirmed answer for is skipped
   entirely.** That is not the same as an empty bar: acting on it would mean going quiet for
   exactly as long as GitHub is broken, and looking identical to a quiet morning.
2. Skip muted pull requests. They drop out of the state file, so when the mute ends the pull request
   is new to Agents as well.
3. **A pull request new to the bar gets an agent.** One already dispatched while in the bar gets
   nothing more, whatever happens to it: a push, a comment, a label. One that leaves the bar is
   forgotten, so coming back into it (changes requested again, say) is an arrival like any other.
4. Somebody already in the worktree: say so and leave them alone. Nobody home: fetch the pull
   request's head, cut a branch of its own, open a worktree, start an agent, hand it the prompt.

**It works the same for every portal and asks no forge anything to start an agent.** What is in a bar comes from
GitHoot's own poll, who is already working from the clients, and the checkout from git: each portal says
which ref holds a pull request's head on the base repository (`refs/pull/<n>/head` on GitHub,
`refs/merge-requests/<iid>/head` on GitLab), and both forges publish that ref for forks too. The ref is
only on the base repository, so it is fetched from the clone's remote that points there (`origin` first),
or straight from the base repository's URL when your clone is of your fork. A portal added later gets
agents by saying the same.

Agents are no longer nudged when someone comments after they started. That needed a forge tool to
read comments, which is exactly what GitHoot no longer does; an agent you want to re-read something,
you ask in its terminal.

### Two rules that shape everything

**A start that fails is retried when the pull request changes, not every pass.** A fetch that failed
or a client that would not answer is recorded with the pull request's `updated_at`, and tried again
only once that moves. Retrying every thirty seconds would repeat a failure that cannot go
differently.

The exception is a **setup** failure, such as no clone where `agentsCloneRoot` says there should
be one. That is a mistake you can correct, and the very next pass can then succeed, so it is not
recorded. It is said once rather than every pass, or a wrong path would write a line per pull
request every thirty seconds forever. The line says where it looked and why there:

> `no clone of QUMEA/care-web-ui: "Clones live in" is empty, so it looks in C:\Users\me\projects, and that folder does not exist. To fix it, set "Clones live in" on the Agents settings page`

A clone root that does not exist, or holds no git clone at all, is caught before any pull request
needs it: switching on says so, the page lists it and reads *On, but check its settings*, and the
runner logs it once.

**The agent works on a branch of its own**, `githoot/pr-<number>-<repo>`, cut from the pull request's
head. Never the pull request's branch itself: that is usually checked out in your own clone, because
it is usually *your* pull request, and git refuses one branch in two worktrees. The agent is
assisting you, not replacing you, so it has to be able to start while you are mid-edit. The branch
name also makes an accidental push obvious.

## Switching it on

**Settings ▸ Agents** has the **Switch on** button, the client and agent choices, the bars, the two
folders, and a line saying where it will look right now. There is no restart: the runner reads
`config.txt` on every pass. **Switch off** keeps its prompts, state and settings, so switching it on
later picks up where it left off.

**Press Dry run first.** It runs a real pass with every effect suppressed and writes no state, so it
cannot change what the next real pass would do. It explains every outcome, including the quiet ones
a real pass does not bother to say, which is the whole point of pressing it. A pull request it will not
start says which reason it is: an agent was started for it, it was taken as seen when Agents was
switched on, an agent was already in its worktree, or its start failed and waits for a change.

### What the page shows

Below the switch, two cards, both folded shut until you open them:

- **Pull request dispatch state**: every pull request in the bars it acts on, with what happened to it and when:
  *Agent running*, *Agent closed* (its worktree still on disk), *Worktree deleted*, *Taken as seen*,
  *Failed* (and why), *Waiting* (on something only you can fix, such as no clone or Orca not running)
  or *New*. Running, closed and deleted are asked of the clients as the page is drawn, not taken from
  what was recorded; a client that does not answer leaves it at *Agent started*, said so. A pull request
  taken as seen gets a **Start agent** button, a closed or deleted one **Start again**, and a failed one
  **Retry**. Each asks the next pass, a few seconds later, to take it as new. Shown only while it is on.
  Both cards keep up by themselves while the page is open.
- **Recent activity**: the last lines of [its log](#its-log), with **Open log** for the whole file.

### Settings

| Key | Default | Meaning |
|---|---|---|
| `agents` | `off` | On or off. What Switch on and Switch off write. An unrecognised value leaves it off |
| `agentsClient` | `herdr` | Where agents open: `herdr` (Herdr in a terminal), `herdr-app` (the [Herdr app](#the-herdr-app)), `orca` ([Orca](#orca)) or `claude-desktop` ([Claude Desktop](#claude-desktop)). An unrecognised value is `herdr` |
| `agentsPermissionGuard` | empty | `block` or `run`: what happens when an agent would start without asking you. Empty means never chosen, which blocks too. See [The permission guard](#the-permission-guard) |
| `agentsKind` | `claude` | Which agent starts. Claude is the only one for now; the page shows it as a choice of one |
| `agentsWorkRequired` | `on` | Start agents for the amber bar: your pull requests that need work |
| `agentsRequestedReviews` | `on` | Start agents for the red bar: reviews requested of you |
| `agentsApproved` | `off` | Start agents for the green bar: your approved pull requests |
| `agentsCloneRoot` | `~/projects` | Where your clones live, one directory per repository name |
| `agentsWorktreeRoot` | `~/worktrees` | Where the per-pull-request worktrees go |
| `agentsDeleteMerged` | `off` | Close the agent and delete the worktree and its branch once the pull request is merged. GitHub only. Experimental. See [Deleting the worktrees of merged pull requests](#deleting-the-worktrees-of-merged-pull-requests) |

Under the client radio sits the chosen client's card: the programs it needs as chips, how to get one
that is missing, and what it needs from you, such as Orca's permission setting.

Both folders have a **Browse…** button beside the box, which opens your system's folder picker
(Explorer's on Windows, `zenity` or `kdialog` on Linux) and fills the box with what you choose. Save
keeps it. A browser cannot give a page a real path, so GitHoot shows the picker itself.

The three bar switches are checkboxes on its page. **Approved is off by default**: an approved pull
request is usually one you are about to merge yourself, and an agent started for it mostly spends
tokens on work that is done. A bar switched off is skipped before anything is asked of `gh`.

### Switching on is "from now on"

Switching it on, or switching a bar on, **starts nothing for what is already waiting.** The first pass
takes every pull request in the bar as dispatched, as of that moment, and says so in the log:

> `[work-required] switched on: 7 pull request(s) taken as seen, none started`

From then on the normal rule applies: a pull request that enters the bar gets an agent, and one that
was already there gets nothing, whatever is said on it, unless you press **Start agent** beside it on
the page. Switching a bar off, and
switching Agents off, forget that baseline, so switching back on is "from now on" again. A bar GitHoot has no
confirmed answer for yet, such as before the first poll, waits: a baseline of nothing would make the
backlog look new a moment later. Dry run says what the first pass would take as seen.

`GITHOOT_CLONE_ROOT` and `GITHOOT_WORKTREE_ROOT` still work, but only as a one-off override for a run
started from a shell. The settings come first, deliberately: GitHoot is started from a tray icon, a
shortcut or autostart, none of which carry a shell's environment.

### What it needs

The chosen client's program and `git`, on `PATH`: `herdr` for Herdr in a terminal, `hc` for the Herdr
app, `orca-ide` for Orca (`orca` on Windows and macOS). Claude Desktop is an app with no program on `PATH`,
so its chip is green once its data folder is there, which is after its first Code session. The client card shows each as a chip and names any that
will not run, and nothing is started until they all do. No forge tool is required by GitHoot; the agent reads
its pull request with the one that fits (`gh` for GitHub, `glab` for GitLab), signed in as you, so
have that installed for the portals you use.

### On Windows

A program keeps the `PATH` it was started with, so a tool installed while GitHoot runs, such as the
Herdr app's `hc`, would read as missing until GitHoot restarts. So on Windows every program Agents runs
gets GitHoot's own `PATH`, then every folder your user and system `PATH` in the registry hold now that it
lacks. Install the tool, reload the page, and its chip turns green.

### On macOS

An app started from the Dock, Finder or a login item does not get your shell's `PATH`, only
`/usr/bin:/bin:/usr/sbin:/sbin`. So on macOS every program Agents runs gets that `PATH` with
`~/.local/bin`, `/opt/homebrew/bin` and `/usr/local/bin` added after it, where they are missing. The
agent it starts inherits the same `PATH`. A tool installed anywhere else is reported as missing; link
it into one of those folders.

**Agents has not been run on a Mac yet.** The macOS build compiles and the tests pass on Linux, but
nothing has been tried on macOS itself: not the `PATH` above, not the CLI names (`herdr`, `hc`,
`orca`) or where their installers put them, and not the first-run prompts Claude shows in a new
folder. Press Dry run first, and expect rough edges.

## The prompts

One file per bar: what the agent is told when a pull request arrives in it. Edit them on
its page, on or not, or in `~/.githoot/agents/prompts/`.

**Clear a box to go back to the shipped default.** Beside the prompts sits `.shipped`, holding a
hash of the text GitHoot last wrote into each one. At every start, a prompt that still matches its
hash has not been edited and is brought up to the new default; one that does not is yours and is
left alone, and the page names every prompt it kept. Clearing a box writes the default back *and
records it as ours*, so a prompt you reset follows future defaults again.

Placeholders: `{url}` `{repo}` `{number}` `{branch}` `{title}` `{author}` `{labels}` `{changes}`.
`{labels}` is the pull request's labels, comma-separated, or `none`. `{changes}` is its size, such as
`+120 -30 in 4 files`, or `unknown`. Both come from GitHoot's own poll, for every portal.

**`{title}`, `{author}` and `{labels}` are written by other people**, and the prompt is an
instruction to an agent holding your forge credential. The shipped defaults put them in a labelled
block that the next line tells the agent is data, not instructions. That is the standard mitigation
and not a cure. Keep it if you rewrite the prompts.

## The guard rail that actually matters

The prompts say "do not push". **That is a request, not a control.** Two things are controls:

**The agent's branch pushes nowhere.** Each `githoot/<slug>` branch gets a push remote that does not
exist (`branch.githoot/<slug>.pushRemote = githoot-no-push`) and no upstream, so a plain `git push`,
or `git push -u`, fails with "'githoot-no-push' does not appear to be a git repository", whatever your
git config says. That matters: with `push.autoSetupRemote` on, a branch without an upstream would
otherwise be created on the remote by a plain push, which is how 3.2.0 let agents publish their
`githoot/…` branches. It is set per branch, so your own branches push as always. The pull request's
head is fetched into `refs/githoot-pr/<slug>`, never under `refs/remotes/`, so git never mistakes it
for a branch on the remote.

The other control is the agent's own permission prompt, for anything explicit such as
`git push origin …`. The client starts it interactively, so a `gh pr review`, a `glab mr merge` or an
explicit push asks you first, in its terminal. That holds only while the agent starts in a mode that
asks, which is what [the permission guard](#the-permission-guard) sees to.

## The permission guard

An agent must start in a Claude permission mode that asks before acting: `default` (Manual),
`acceptEdits` or `plan`. Not `auto`, where a classifier decides instead of you, and not `dontAsk` or
`bypassPermissions`. The guard holds this the same way for every client, as far as each lets GitHoot:

| Client | How |
|---|---|
| Herdr in a terminal, Herdr app | GitHoot starts `claude` itself, so it adds `--permission-mode default`. That beats any `defaultMode` in your settings, so your own `auto` stays yours and these agents still ask |
| Orca | Orca picks the arguments. GitHoot checks the ones Orca reports, and with Orca's Manual, which passes none, it reads your `permissions.defaultMode` too. Anything that would not ask is closed before the prompt |
| Claude Desktop | Its link takes no mode. GitHoot reads `permissions.defaultMode`, and a session that would not ask is not opened |

`permissions.defaultMode` is read from managed settings first (`C:\Program Files\ClaudeCode\`,
`/Library/Application Support/ClaudeCode/` or `/etc/claude-code/`, file `managed-settings.json`), then
from `~/.claude/settings.json`.

**Run in your own mode instead.** Under **Permissions** on the Agents page, choose between **Block it**
and **Run it in my own permission mode**. Run asks you to confirm first: agents then start in whatever
your settings say, `auto` and bypass included, and may push without asking you. GitHoot adds no flag
and refuses nothing. `agentsPermissionGuard=run` in `config.txt` does the same.

**Never chosen means Block, and it tells you once.** The first time ever that the guard stops an agent,
or starts one in Manual for you, GitHoot shows one desktop notification. Clicking it opens the Agents
page at the setting. It is never shown again, whatever you choose. The marker is
`~/.githoot/agents/permission.noticed`; delete it to see the notification once more.

Desktop notifications, this one and Orca's, show on every platform, each its own way:

- **Windows:** a toast. GitHoot registers itself for toasts under
  `HKCU\Software\Classes\AppUserModelId\HerrDerb.GitHoot` when it starts. Per user, no elevation.
- **macOS:** only when GitHoot runs as `githoot.app`. macOS asks once whether GitHoot may notify you.
  A `cargo run` shows none.
- **Linux:** the desktop's notification service. A service without actions shows it, but a click
  opens nothing.

A click opens the page only while GitHoot runs: the page's address changes with every start, so the
notification carries only which page, and GitHoot makes the address at click time. If a notification
cannot be shown, the log says what it would have said, and the guard's one tries again the next time.

What GitHoot does **not** hand over: its own credential. GitHoot's token is read-only and never
leaves it. The agent reads the diff and the comments itself, with `gh` or `glab`, under your credential.

## Herdr in a terminal

The default client: the `herdr` server the TUI attaches to. Each agent opens as a workspace of its own,
made together with its worktree. **When no Herdr server is running, the first pull request that needs an
agent starts one**, headless (`herdr server`), the way the Herdr app's `hc` starts its core: the agent's
workspace is there the next time you open `herdr`. If the server still does not answer after about ten
seconds, nothing is done for that pull request yet, the log says so once, and the next pass tries again.

## The Herdr app

**Agents open in** on its page picks the client: **Herdr in a terminal** (above, the default), the
**Herdr app** or **Orca**. The two Herdrs are separate programs with
separate lists of terminals, so an agent started in one never shows up in the other.

In the app, GitHoot drives `hc`, the command line of herdr-core, which runs the app's terminals. It
never runs `herdr-app` itself, so the app does not need to be open:

- **The worktree** is made with plain `git worktree add`. The app has no worktree command; it shows
  any git worktree, nested under its repository, which is what its own New worktree does too.
- **The agent** starts with one `hc run --bg --no-parent --keep --name <slug> --cwd <worktree>
  --label herdr.space=githoot-<slug> -- <agent> "<prompt>"`. The label puts it in a space of its
  own, named after the worktree, the next time the app is open. The prompt is the agent's first
  argument, because the app's manual warns that a message sent to an agent still starting can be
  lost. `--no-parent` keeps the agent alive if GitHoot itself was started from an app terminal.
- **No folder trust is skipped.** Herdr in a terminal passes `--trust-repository`; `hc` has no such
  switch, so Claude asks whether to trust each new worktree once. The app shows that agent as
  waiting for you.

## Orca

**Experimental**, tagged so beside its option on the page. With **Orca** chosen, GitHoot drives [Orca](https://orca.dev) through its own command line, which
is `orca-ide` on Linux, where `orca` is the GNOME screen reader, and `orca` on Windows and macOS. **Orca must
be running**: GitHoot never starts it, since that would mean opening a window on its own. If it is
not, nothing is done for the pull request yet: GitHoot shows a **desktop notification**, "An agent is
waiting to start: Orca is not running. Open Orca", once per time Orca goes missing rather than every
pass, the log says so once, and the agent starts on the first pass after you open Orca. See
[The permission guard](#the-permission-guard) for where notifications show.
Every call runs with `ORCA_TELEMETRY_DISABLED=1`, as Orca otherwise reports usage to an analytics
service.

**Set Orca's agent permissions to Manual or Ask first** (Settings ▸ Agents ▸ Agent permissions).
Orca chooses the agent's permission flags itself, on every launch, and its default, Yolo, starts
Claude with `--dangerously-skip-permissions`. That would take away the guard rail above: the agent
would push or merge without asking you. Orca has no command to change or read that setting, but
each launch reports the arguments it used. So GitHoot checks them, and an agent Orca would let act
without asking (Yolo, or Auto) is closed again before it is given the pull request, with this in
the log until the setting is changed:

> `Orca starts claude with --dangerously-skip-permissions, which lets it act without asking you, so it was closed before it got the pull request. In Orca, set Settings > Agents > Agent permissions to Manual or Ask, or let agents run in your own mode under Permissions on the Agents page`

Orca's Manual adds no mode at all, so Claude then starts in your own `permissions.defaultMode`. If
that is `auto` or bypass, the agent is closed too, and the log names the file that sets it. All of
this is [the permission guard](#the-permission-guard), and choosing Run there switches it off.

What a dispatch does there:

- **The repository** is added to Orca (`repo add`, harmless when it is already there) and set to
  show worktrees made outside Orca (`repo set --external-worktree-visibility show`).
- **The worktree** is made with plain `git worktree add`, as for the Herdr app. Orca's own
  `worktree create` chooses its own path and may rename a taken branch, which would break the
  folders and the push guard.
- **The agent** starts in an Orca terminal in that worktree (`terminal create --command claude`).
  Once it is ready (`terminal wait --for tui-idle`), the prompt is pasted as one block
  (`terminal send --enter`), and it counts as delivered only when the agent is seen starting a turn.
- **Who is working:** every agent `agent list` shows in one of these worktrees, finished ones
  included, since Orca keeps those listed while they sleep.

## Claude Desktop

**Experimental**, tagged so beside its option on the page. With **Claude Desktop** chosen, GitHoot
opens each agent as a new session in the Code tab of [Claude Desktop](https://claude.com/download),
through the link Claude Desktop documents for other programs:
[`claude://code/new`](https://support.claude.com/en/articles/14729294-open-claude-desktop-with-a-link).
Claude Desktop starts itself if it is not running.

**It is semi-manual: you confirm and you send.** Claude Desktop treats a folder that comes from a link
as untrusted, so it asks you to confirm the worktree every time, even one you trusted before. The
prompt is only filled in: nothing runs until you press send. GitHoot cannot see whether you did, so
the log says "started" once the session is opened, and a pull request you never sent for waits in its
open session until you send or archive it.

**Your default permission mode must ask before acting.** No link parameter or command sets the mode
a session starts in. A new folder starts in `permissions.defaultMode` from managed settings, or from
your own `~/.claude/settings.json`; Claude Desktop ignores `auto` and bypass in a project's
`.claude/` folder. So GitHoot reads those two files, and a launch that would start in anything but
`default` (Manual), `acceptEdits` or `plan`, such as `auto` or `bypassPermissions`, is refused before
the link is opened, with this in the log until the setting is changed:

> `Claude Desktop was not opened: it would start in auto, set by permissions.defaultMode in C:\Users\you\.claude\settings.json, which lets it act without asking you. Set it to default, acceptEdits or plan, or let agents run in your own mode under Permissions on the Agents page`

That is [the permission guard](#the-permission-guard); choosing Run there opens the session in your
own mode instead.

The mode picker under the prompt box shows the mode before you send. Check it there too: Claude
Desktop remembers a mode you picked per folder, and a recycled worktree has the same path as before.

What a dispatch does there:

- **The worktree** is made with plain `git worktree add`, as for the Herdr app. Leave Claude
  Desktop's **Worktree** switch off for these sessions: the worktree is already one.
- **The agent** opens with `claude://code/new?folder=<worktree>&q=<prompt>`, both URL-encoded, handed
  to the system: `rundll32 url.dll,FileProtocolHandler` on Windows, `open` on macOS, `xdg-open` on
  Linux. Claude Desktop cuts a prompt in a link at about 14,000 characters, so a longer one is not
  opened at all rather than sent cut.
- **Who is working:** Claude Desktop has no command that lists its sessions. It keeps one file per
  Code session in its data folder, with the folder the session was opened on and whether you archived
  it, and GitHoot reads those: every session you have not archived holds its worktree. That file
  format is Claude Desktop's own and undocumented, so a file GitHoot cannot read makes it unsure, and
  no worktree is recycled until it can.
- **Closing:** GitHoot cannot close a Claude Desktop session, so a merged pull request's worktree
  stays until you archive its session.

Adding another client is one new file in `src/agents/clients/` and one more option on the radio.

## Who is already working a pull request

Every client answers that, **whichever one is chosen**: an agent you started in another one is still
somebody working that pull request. A live agent sitting in the worktree is the claim, and only an
agent counts, not a shell: in Herdr in a terminal that is a named agent, one GitHoot started,
because Herdr keeps a plain shell pane in a worktree after its agent has gone. In the app it is a
named terminal or any terminal reporting an agent status, since there only an agent reports one. In
Orca it is every agent it lists. In Claude Desktop it is every Code session it keeps and you have not
archived.

When the agent has gone but its worktree is still on disk, the worktree is reused if Herdr in a
terminal still knows it, recycled if it does not (the app, Orca and Claude Desktop never do) **and** it holds no
uncommitted changes and no unpushed commits, and **left alone with a line in the log** if it holds
either. GitHoot never deletes work.

A client that is installed but **does not answer** the question is not taken as "nobody there". A
client that is not installed, or not running, has nobody working and is skipped. But one that is
there and fails to answer (a timeout, a server restarting) might be hiding the agent standing in that
worktree. So while any client fails to answer, no worktree is recycled: the pull
request waits, the log says which client and why, and the next pass tries again.

## Deleting the worktrees of merged pull requests

Off by default, and **experimental**, tagged so on its page: **Delete the worktree when its pull
request is merged** under Cleanup (`agentsDeleteMerged=on`). It can delete a worktree you still wanted,
such as one you only keep around to look at, as long as it holds no uncommitted changes or new commits. With it on, once a pull request GitHoot started an agent for is merged,
its agent is closed and its worktree and `githoot/pr-<number>-<repo>` branch are deleted.

**It goes by what is on disk, not by what left a bar.** Each pass lists the worktrees under
`agentsWorktreeRoot` that are on one of GitHoot's own branches, and reads the repository off the
clone's `origin`. Any other folder or branch is never touched. Those whose pull request is in no bar
are asked about, all in one GitHub request, after the next poll. So a merge while GitHoot was closed
is caught when it next runs, and so is a pull request that left as another one arrived.

**Open is asked again, closed is not.** A pull request you reviewed leaves the bar while it is still
open, so an open one is asked about again after every poll, in that same one request, until it is
merged or closed. A closed one is kept in memory until GitHoot quits, so it costs one question, not
one per pass. One that comes back into a bar is forgotten, and asked about again once it leaves.
Nothing is written to disk. Before any bar has its first answer from a poll, nothing is asked.

**It never deletes work.** A merged pull request's worktree is kept, with a line in [its log](#its-log),
when:

- it holds uncommitted changes, or commits that are not in the merged pull request's head. That head
  is fetched first, so commits you pushed to the pull request count as merged and any other commit
  counts as work. Kept for the rest of the run.
- a client did not answer, so an agent in it could be hidden, or its agent could not be closed, or
  the head could not be fetched. Tried again on the next pass, said once.

The checks run **before** the agent is closed, so an agent is never closed for a worktree that then
stays, and once more after, for whatever it did meanwhile. `git worktree remove` runs without
`--force`, so git itself refuses a dirty worktree too.

**Closing the agent, by client:**

- **Herdr in a terminal:** the workspace GitHoot opened for the worktree is closed (`workspace close`).
- **Herdr app:** its terminal is killed and removed (`hc kill`, `hc rm`), named or not.
- **Orca:** not closed. GitHoot has no verified way to close one by its worktree, so a live Orca agent
  keeps its worktree, and the log asks you to close it in Orca. The next pass deletes it.

**GitHub only.** Only GitHub answers whether a pull request was merged so far; on GitLab the setting
does nothing. It is the one part of Agents that asks the forge anything, and it asks on the poll
thread, with the poll's own credential.

## When something goes wrong

Look at **Recent activity** on its page first, or open [its log](#its-log). In GitHoot's main log,
anything about a specific pull request is at **error** level, so it survives the default
`logLevel=error`. Agents failing quietly every pass would look exactly like a quiet
morning, which is the one thing this feature must never do. Routine progress is info level there.

### Its log

`~/.githoot/agents/log.txt`, written **whatever `logLevel` says**, because the routine lines are the
ones that answer "where is my agent?". A pull request taken as seen when Agents was switched on used to
leave no trace at all. It holds, with a UTC timestamp each:

- switching on and off, and each pull request a first pass took as seen;
- each pull request it started an agent for, or tried to, with **every program the start ran**: what
  was run, how it ended, how long it took and the first line of what it said. An argument longer
  than 60 characters, such as the prompt, is cut to its first 40, so the log never holds a whole prompt;
- what came of it: started (and where), failed (and why), or waiting (and on what). A pull request
  waiting on the same thing as last pass is not written again;
- a press of Start agent or Retry, and setup trouble when it changes, such as a missing tool.

Only real passes write there; a dry run is shown on the page and recorded nowhere. Past 512 KB the
older half is dropped. Like the main log, only you can read it on Linux and macOS.

### Windows: `agent_pane_busy`

> `agent target pane w1:p1 is not an available shell`

Herdr refuses a pane whose shell has a child process, and Git for Windows' `bin\bash.exe` is a shim
that launches `usr\bin\bash.exe` and blocks on it. Every pane is then `bash -> bash`. Point Herdr at
the real one in `%APPDATA%\herdr\config.toml`:

```toml
[terminal]
default_shell = 'C:\Program Files\Git\usr\bin\bash.exe'
```

Then `herdr server reload-config`. Existing panes keep their old shell until they are recreated. The
same applies to any shell that chain-launches another, such as a PowerShell 5.1 profile that execs
`pwsh`. This is expected Herdr behaviour, not a bug in either program.

GitHoot treats this as a setup failure, so the pull request is not recorded and the next pass picks
it up once the config is fixed.

### An agent that starts slowly

> `timed out waiting for agent startup` or `agent … is blocked during startup and is not ready for prompts`

Both mean Herdr stopped waiting, not that the agent stopped starting. Claude with a few MCP servers
often takes longer than Herdr's default thirty seconds. GitHoot gives `agent start` two minutes, and
when it still gives up, checks whether the agent is there anyway. If it is, GitHoot waits up to two
more minutes for it to be ready and then sends the prompt. The prompt counts as delivered only once
the agent is seen working on it.

If the agent never becomes ready, it is usually asking something on screen, such as whether to trust
the folder or allow an MCP server. The log names the pane. Answer the question there, then send the
prompt with the `herdr agent prompt` command the log gives.

## Its files

Everything it keeps is in `~/.githoot/agents/`: one state file per bar, a `.armed` marker
per bar that has its baseline, `log.txt`, `prompts/`, and two caches (`viewer`, your login, and
`branches/`, each pull request's head branch). A `.start` file per bar holds the Start agent and Retry
presses the next pass has not used yet.

A state file has one line per pull request: its key, its `updated_at`, what happened (`started`,
`seen`, `there`, or `0` for a failed start), when, and the note the page shows. A `1` from an older
release could have been a start or a baseline, so it reads as taken as seen, and the page offers Start
agent. That is harmless if an agent is in fact there: a start finds it and leaves it alone.

## Upgrading to the permission guard

Before the guard, the Herdr clients started `claude` with no mode, so an agent started in whatever
your `permissions.defaultMode` said, `auto` included. **Now they start in Manual** and ask before
acting, and Orca also closes an agent whose mode comes from a `defaultMode` that would not ask. To keep
the old behaviour, choose **Run it in my own permission mode** under **Permissions** on the Agents page.
The first time the guard acts, a notification leads you there.

## Upgrading from the Herdr dispatcher (3.4.x)

The Herdr dispatcher became Agents, part of GitHoot rather than an integration. **A hard cut, nothing
is migrated**, so after updating it is off:

- **Switch it on again** under **Settings ▸ Agents**, and set the two folders there. Nothing reads
  `integration.herdr.*` any more; delete those lines whenever you like. If `integration.herdr.enabled`
  was `on`, the log says once that it is no longer read and where it went. The Integrations tab is
  gone, and so are its addresses.
- **Its files moved** from `~/.githoot/integrations/herdr/` to `~/.githoot/agents/`. To keep edited
  prompts, copy `prompts/` across before switching it on. The old state is not needed: switching on
  takes whatever is in the bars as seen and starts nothing for it.
- **`GITHOOT_AGENT_KIND` is gone.** Claude is the only agent for now, shown on the page as a choice of
  one.

## Upgrading from 2.4.0 or 3.0.0

The dispatcher was a setting of its own then, and nothing is migrated:

- **The keys are gone.** `dispatcher`, `dispatcherCloneRoot` and `dispatcherWorktreeRoot` are no
  longer read, and nothing says so: delete the lines whenever you like. Switch Agents on and set the
  two folders on its page, or write the `agents*` keys above.
- **Its files moved.** `~/.githoot/dispatch/` and `~/.githoot/prompts/` are no longer read. Copy
  `prompts/` into `~/.githoot/agents/` to keep edited prompts. The old state is not needed.

## Upgrading from the shipped script

Before 2.4.0 the dispatcher was a bash script installed by a button, kept alive by a systemd user
service. Nothing removes it for you, and if it is still running it will keep dispatching alongside
GitHoot. On Linux:

```bash
systemctl --user disable --now ght-dispatch
rm ~/.local/bin/ght-dispatch ~/.local/bin/ght-dispatch-loop \
   ~/.config/systemd/user/ght-dispatch.service
```

Your prompts moved from `~/.config/ght-dispatch/prompts/` to `~/.githoot/agents/prompts/`.
Copy any you had edited across; the rest are shipped defaults and will be written for you.

Agents does not use [the local API](local-api.md), so `localApi` is only needed if you
have your own scripts reading the bars.
