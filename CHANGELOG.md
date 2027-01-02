# Changelog

Versioning starts here (2026-07-16). Everything before today shipped as
`0.1.0` in nine days of continuous deployment; the 0.1.0 section below is
a coarse retrospective, not a release ledger — the design log
(newest last) is the fine-grained history. Tenant/cloud deploys should
pin release tags, never a branch.

## 0.5.118 — 2027-01-02

### Added
- **A task is one short line, with a note behind it.** Click a task to open it
  in place, read or write its note, and change its date or items. Adding a task
  has a box for the note, and a long text is split: the first sentence is the
  task, the rest its note. A long task from before shows its first sentence. The
  same over MCP and in the shell (`task add --note`, `task edit`, `task show`).
- **A task's note goes to the agent with it.** You see the note as you give the
  task, can change it there, or leave it out (`task give --no-note`). A note in
  your vault is never sent, and you are told when one wasn't and why. A note you
  didn't write waits for your OK unless you read it first. An agent can now be
  given up to 16,000 characters.
- **Work suggested for an agent waits on your Desk, not in your list.** Each is
  one line, who would do what, with Start, Change and Dismiss, and its full
  instructions a click away. It no longer waits among Tend's proposed memories.
  In the shell: `hearthloom task propose`.
- **An agent's tasks, readable.** The Results tab is now Tasks: a list by day,
  with filters. Open a task for the whole request, its report, what it told you,
  its checks, what it read and wrote, and what it cost. In the shell:
  `hearthloom agents tasks`, `agents task`.
- Web addresses in tasks, requests, messages and reports are links. One in an
  action that waits for your OK is not: opening it would do part of that before
  you answer.

### Fixed
- "Last report", "Whole report", a settled thread's summary and the memories an
  answer cites open the thing itself. They led to an empty search.
- A quote in a task no longer changes when the task is edited, and a goal shows
  the note made for it.
- Giving one of Tend's proposals to an agent no longer leaves out its note.
- A sync could put back the older words of a note, and notes from another of your
  computers weren't found by search.
- A closed side panel no longer casts a shadow on the page's edge.
- A connected app's page no longer points to a Memory tab it doesn't have.

### Security
- With the vault locked, a task's card could show what a run said although its
  report was in the vault, and a goal the title of its note.
- Another app's key could swap the note on a task.
- Putting a task in your vault now puts away every run it was given for, the
  earlier ones too.
- An Antigravity agent's commands can no longer read a `.env` inside a
  `.claude`, `.gemini`, `.codex` or `.agents` folder.

## 0.5.117 — 2027-01-01

### Changed
- **Antigravity agents run under the same controls as Claude Code and Codex
  ones.** Every file they read or change, every command and every tool call is
  decided by your rules before it happens, a refusal lets the work go on, and
  Antigravity's own sandbox holds its commands to the agent's envelope. They can
  read your record and use tool servers, as their access allows, and their
  tokens are recorded. A used-up plan or a missing sign-in is said in plain
  words.
- An Antigravity agent runs only from a vetted copy: run
  `scripts/install-agy.sh` once. Your own `agy` and its settings are left alone.
  Until you save its envelope, an agent from before has no network and still
  asks you about everything. Fetch tasks, approved procedures and adopted skills
  aren't for Antigravity agents yet.

### Security
- An Antigravity agent no longer runs the hooks or reads the settings of the
  folder it works in, and its commands can't change a repository's hooks.
- An Antigravity agent moves only to a machine whose Hearthloom holds it to its
  envelope.
- An agent's job is held to its folders as they were when it started: changing
  a link on the way to one of them opens nothing new to it.
- A Codex agent can't change what a link named like `.claude`, or one among
  git's own settings, leads to. Your own git settings and coding agents'
  folders stay shut too where a link keeps them in the folder it works in.

## 0.5.116 — 2027-01-01

### Added
- **Tell an agent something once, and it remembers.** Each agent's page has a
  Memory tab: say how you like things done, or what it should know, and it
  follows that from its next job on. If two things disagree, the newer one
  counts. You can change or remove each one, and undo a removal. It never
  changes what the agent may read or do, and only you can add to it. A job's
  result says how much of it the agent had. What the agent is for, as set on its
  Setup tab, now reaches its jobs too. From the shell:
  `hearthloom agents tell` and `hearthloom agents memory`. Schema v91:
  `agent_guidance`, `agent_tasks.told`.
- **Give an agent its own Slack channel, and talk with it there.** Make a
  private channel, add Hearthloom to it, and choose it on the agent's Messages
  tab. The agent's messages go there, and with **Answer me in Slack** on, it
  answers what you write there: as itself, knowing what it is for, what you told
  it and its own jobs. It keeps what you tell it, in your own words, and says so,
  so that you can undo it. Ask it for work and it puts up a job, which always
  waits for your OK in Hearthloom. It answers only you, only where no one else
  can read, and reads no more than both the channel and the agent may. The page
  and `hearthloom channels` say for each agent whether it answers there, or why
  not. See `docs/messaging.md`. Schema v91: `channel_asks.agent`,
  `channel_asks.told`.

### Changed
- The note on style under "How it communicates" shows only where you wrote one,
  as an earlier note. New ones go in Memory.

## 0.5.115 — 2027-01-01

### Fixed
- An app that can see your agents can open one by the id its search gave.
- The daily digest no longer calls work under way when your record holds only
  the plan for it.
- Asked in your messaging app, Ask knows that it is you who asks: "my" and "me"
  are you, and it no longer takes you for someone else in your own record.
- Someone you said isn't you is no longer used as your name, in a mail draft
  either.
- `hearthloom auth login --key` signs in to a hosted node, which has no
  password of yours.

### Security
- The key in `~/.hearthloom/.env` opens the node on this computer and is never
  sent to another one. For those, sign in once with `auth login`, or set
  `HEARTHLOOM_API_KEY` in the shell.

## 0.5.114 — 2027-01-01

### Fixed
- A command given while Hearthloom is busy waits for it, and never starts a
  second copy beside it. A second copy now stops before it opens your record.

### Security
- A Claude Code agent's edit is checked again after you approve it, as the other
  agents' are: one a link has led anywhere else meanwhile is refused. The card
  says where a file outside its folder really is, including one written with
  `~` or reached through a second name for the same file.
- An Antigravity agent's command that asks to run outside its sandbox is
  refused, whatever your rules say.

## 0.5.113 — 2027-01-01

### Changed
- **Codex agents run under the same controls as Claude Code ones.** Hearthloom
  speaks to Codex directly, without the adapter or Node. Every command, file
  change and tool call is decided by your rules, a refusal lets it go on, and
  Codex's own sandbox holds its commands to the agent's envelope: its folder,
  the folders it may write, its network and its secrets. Git works there in a
  linked worktree too.
- A Codex agent can read your record and use tool servers, as its access
  allows, and its tokens are recorded. A used-up limit or an expired sign-in is
  said in plain words, and testing the agent proves the sign-in.
- An existing Codex install keeps working. Until you set its envelope, a Codex
  agent has no network. Fetch tasks, approved procedures and adopted skills
  aren't for Codex agents yet.

### Security
- A Codex agent's commands can no longer read the whole disk: only its folder,
  the folders you allow and the system's programs. Tools kept in your home
  folder, and repositories inside the working folder, are out of their reach.
- An edit an agent asks to make outside its folder (Codex, Antigravity) says on
  its card which file it really is, and is refused if a link leads it anywhere
  else by the time you approve.
- A Codex agent moves only to a machine whose Hearthloom holds it to its
  envelope.

## 0.5.112 — 2027-01-01

### Changed
- **Settings** is one list you can search in everyday words (backup, money),
  with the state of each thing beside it and a page for each. Background work
  is grouped by what it is for, and a pass that waits says for what.
- **Integrations** opens with what is connected and what needs you. "Add a
  connection" holds the whole list, every import included.
- **Access & rules**, of an agent and of all agents, opens with what applies
  now; the settings are in closed groups below. Saving one group keeps what you
  changed in the others, and leaving with unsaved changes asks first.
- Long explanations are folded away under a name. Old links keep working.
- What couldn't be loaded says so, with Retry, and when the vault locks the
  private parts of every settings page go, while a key or code shown once stays.

### Security
- On a Mac, a new key goes to the keychain without being on a command line,
  where other programs of the same user could read it for a moment.
- Elsewhere, the file of a new key or setting is closed to other users from the
  start, not just after it is written.
- `hearthloom auth login` revokes the key it just made when it can't be kept.
- **Codex and Antigravity agents**: the card for a file change says which files,
  a rename's new place included, and shows the change when the agent gives it.
  One that doesn't say which files, or that touches `.git`, a coding agent's
  own settings or Hearthloom's data, is refused; one outside the working folder,
  or of a whole folder, is marked as that.

### Fixed
- Saving a key to a keychain that doesn't answer gives up after two minutes.
- Connecting Slack with a bot token it refuses says which token, and where to
  copy it again.

## 0.5.111 — 2026-12-31

### Fixed
- **Answers in Slack** wait as long as Slack asks for, also when it was
  "Looking…" that Slack was too busy to take.
- When a thread is too long to tell whether an answer arrived in it, the thread
  and the card say so, not that it couldn't be sent.

## 0.5.110 — 2026-12-31

### Added
- **Ask from Slack.** Turn on **Answer me in Slack** on the Slack card, or
  `hearthloom channels answer slack on`, then write to the bot or reply in one
  of its threads. Ask answers there, and a reply under an agent's message is
  about that job. It is off until you turn it on. Only you are answered, only
  where no one else reads, and with no more than the channel may show: nothing
  from your vault. It changes nothing and starts nothing. The answer is a new
  message, so your phone tells you; if it can't be sent, the thread or the
  card says so. Questions and
  answers stay in Ask's history for 7 days. See `docs/messaging.md`. Schema
  v90: `channels.ask_since`, `channels.sees`, `channel_asks`.

### Fixed
- **Connect again** on the Slack card stays until the tokens pass a whole
  check; a message that went, or another problem, no longer hides it. It
  doesn't come back because of a request made with the tokens of before.
- A node upgraded later than another no longer undoes what the other kept in a
  field it didn't know yet: what a channel answers, and a task handed to an
  agent.
- A key whose own limit can't be read is refused. It could still see what its
  agent sees beside its memories.

## 0.5.109 — 2026-12-31

### Added
- **Your agents' messages in your own Slack.** Integrations → Slack, in three
  steps: make the app from a filled-in link, pair it with a code, choose what
  it may show. One thread for each job, to your direct messages or a private
  channel with only you in it. What it may not show arrives as one line and a
  link; nothing from your vault is sent. Quiet hours, pause, and a place for
  each agent. Agents → Messages says of each whether it was sent, is waiting,
  or wasn't and why. It only sends: answering from Slack comes later. In the
  shell: `hearthloom channels`. See `docs/messaging.md`. Schema v89:
  `channels`, `channel_outbox`.
- **Connect again** when Slack no longer takes the tokens, on the Slack card or
  with `hearthloom channels connect slack`. New tokens of the same app keep the
  pairing, places and settings; those of another app or workspace say so, and
  are paired anew.

### Fixed
- When a run has ended and its report isn't here yet, agents, connected apps
  and Ask no longer see its messages, nor do you with the vault locked: only
  the report says whether they belong in your vault. With the vault open you
  always see them; if the report never comes, the message says so.

## 0.5.108 — 2026-12-31

### Added
- **Messages from your agents**, on Agents → Messages and each agent's page:
  when a run finished, didn't finish or needs you, with the start of its
  report. Hearthloom notes these itself, once each; an agent can add a short
  note of its own while it works. Filter by agent and moment; the newest is on
  the agent's card. Kept 30 days, and nothing is sent anywhere. In the shell:
  `hearthloom agents messages`. A message hides once its report or to-do goes
  into the vault, is retired or falls under a privacy rule.
- `hearthloom show <id>` prints one memory whole.
- **How an agent communicates**, on its Messages tab: how much detail, which
  moments to tell you of, and a note on style and what to always include. Its
  reports follow it from the next run; it never allows the agent anything. In
  the shell: `hearthloom agents communicates`. Schema v88: `agent_log`,
  `governance.comms`, `agent_messages.sensitive`, `agent_tasks.report_kept`.

## 0.5.107 — 2026-12-31

### Added
- **Ask knows where a job stands.** It looks up when agent work was asked for,
  approved, started and ended, or what it waits for, and tells a known cause
  from a likely one. Live state beats an old note, and "I can't see that" is
  no longer "it didn't happen". It says which computer it read and how fresh
  that is. Ask through a connection stays read only.
- **See what a connection sees.** Its card, and an agent's page, show the
  newest few things of each kind it would get now. In the shell:
  `hearthloom connections sees|preview` and `agents sees|preview`.
- **From a proposal to work.** A proposal that reads like work can be given to
  an agent from its card, through the same dialog as any task. A connected app
  may propose work for one of your agents; it always waits for you, whatever
  that agent may do by itself. In the shell: `hearthloom quarantine todo`.
  Schema v87: `governance.sees`.

### Changed
- "Everything but the vault" means it. A connected app or agent set to it can
  look up your notes, tasks and goals, agents and their jobs, sources read in
  place, and AI usage as they are now, not only saved memories. Each has its
  own switch (agents: off, status, or status and reports), and the label
  always names what is off.
- Connections you already have gain nothing by themselves: the card says what
  one can't see and asks once, Turn on or Keep off. Turning one on needs the
  vault open.
- Turning a kind off also hides its saved copies from that app or agent
  (finished to-dos, settled notes, other agents' reports).
- Direct MCP lookups and Ask follow the same switches. When an answer needs
  something that is off, it says so and where to turn it on, and the card
  shows what was asked for.
- Accepting a proposed memory says "Saves a memory. Nothing will run.", and its
  card shows everything that will be saved.
- What an agent sees beside its memories can be set, and an agent moved, only
  where that computer's Hearthloom is new enough to keep it.
- A proposal made into a to-do keeps what "done" means, and its words as they were.

## 0.5.106 — 2026-12-31

### Added
- **Agents can make tasks**, for themselves, for each other, or to propose to
  you (MCP `tasks`, mode `add`). They stay in Agents' own, each saying who made
  it, for whom and how it stands; you can take, stop or dismiss any. An
  agent marks its own done, and what they finish is one line per agent under
  "Since you last looked". Work for another agent follows that agent's rules
  and waits for your OK by default; asked by a connected app, always. An
  agent may have 10 open, make 20 a day, and go 2 deep. From the shell: `hearthloom
  task list --agents-own`, `show`, `take-back`, `done` and `dismiss`. Schema
  v86: `agent_todos`.

### Fixed
- Cancelling an agent task also settles the approval that was waiting for it,
  so it no longer stays under "Needs your decision".

## 0.5.105 — 2026-12-31

### Added
- **The to-do list is where you ask agents for work.** The agent mark on a
  task, or For beside Add, opens a dialog: edit what to do, pick an agent or
  "Let AI Choose the Agent", and say what done means and who decides it. Your
  last choice is the default on every device. The list has three parts: Mine, With agents
  and Agents' own. A task an agent finishes leaves the list and shows under
  "Since you last looked" with Reopen, saying whether the agent says it's done
  or it was checked; one it couldn't finish comes back to Mine. Tasks can be
  taken back, and given to a connected app, which sees them when it next
  looks. The agent's own rules and approvals apply as to any other work.
  Schema v85: `tasks.handoff`.
- **The same list for other programs.** An MCP tool, `tasks`, whose modes
  depend on the caller; giving work through it always waits for your OK. From
  the shell: `hearthloom task list|show|give|take-back|done|reopen`, all with
  `--json`.

### Changed
- Desk, Agents and Tend group like with like: one panel, mark and colour per
  idea, the same on all three, with decisions the most prominent. Tend folds
  a question with nothing waiting to one line and fits a phone.
- Agents is for setup, rules and history, with one row per agent; what they are
  working on is on the Desk. Overview,
  Results, Access & rules and Setup have linkable routes, alongside Schedules,
  Messages, History, Recipes & tools, Connected apps, rules and adding an agent.
  Decisions page through approvals and held messages, link waiting boards and
  keep every unanswered owner check. Approval pages filter private items before
  counting or limiting.
- Desk shows quick capture, up to three decisions (with the exact total), five tasks, three projects, three updates and three recent notes.
  Full inventories, goals, mail, shared work and ember widgets have named links.
- The Desk due badge counts only open tasks due today or overdue. Undated
  tasks stay in the list after due work; #today already assigns a date.
- Procedure approval shows exact-commit changes one file at a time, whole
  files on first approval, with unseen characters revealed and explicit
  warnings for files not shown. The read route has the approval's owner and
  vault gate. Clipped action inputs can only be declined, including through
  the API.
- The access choices for connected apps and agents say what they cover: memories
  only, not agents and their jobs, live notes or goals, and of your tasks only those you give them. Connected apps
  and their Ask are told the same, so an old note about an agent is no longer
  taken for its current state.
- The Desk says when agent work is stuck or an agent is stopped.
- A paused schedule no longer shows a next run. Approvals name the agent that
  asks and say how long a scrolling input is.
- Desk and Agents use readable errors with Retry, reflowing layouts, larger
  phone controls and semantic headings. Shared dialogs contain focus and
  return it when closed; notification load failures are visible.

## 0.5.104 — 2026-12-30

Ask over MCP answers in time on a large record. No schema change (v84).

### Fixed
- **Ask over MCP no longer times out on a large record.** Three causes:
  the main search read the whole stored text of every match to rank it
  (now it reads only the ones it returns: about 14 times fewer pages on
  a synthetic record of 150,000 memories); a lookup past its time limit
  kept running and held the store, so everything else waited too (now
  the query itself stops at the limit); and an ask could spend all its
  time on lookups (now an ask over MCP starts no new lookup in its last
  15 seconds, and the first search is held to 8). The memory tools' long
  queries stop after 30 seconds. A search or a `map` that runs out of time
  part-way hands over what it had found.

## 0.5.103 — 2026-12-30

Connected apps: ChatGPT, claude.ai and other MCP clients sign in to a
node with OAuth and read what their clearance allows, with a `fetch`
tool, read-only annotations and an `ask` tool that runs a restricted Ask.
Also the published registry protocol and publishing tools in the CLI,
pinned registry keys, removals and retired publisher keys, Codex (OpenAI)
as an agent, and a serde_json security update. A node's database moves
from schema v83 to v84 when it first starts.

### Added
- **MCP for every client: `fetch`, annotations, instructions, structured
  results.** A fifth memory tool, `fetch {id}`, reads one memory in full
  (id, title, text, link, source/kind/time/area) under exactly the guards
  search uses; a memory the caller may not read is "not found", like one
  that doesn't exist. Every tool now says whether it only reads (MCP
  annotations, so ChatGPT no longer asks before each search), `initialize`
  tells the caller how to use the tools (an agent's key also learns its
  name, role and what it may read, by compartment name), every result
  comes as `structuredContent` beside the text, and the descriptions say
  what the record holds now. Search and fetch results link to the memory
  on your dashboard when the node has a public https address.
- **Connected apps.** Connect ChatGPT, Claude, Claude Code, Codex or any
  MCP client as one of your agents (☰ → Agents → Connected apps, or
  `hearthloom connections add`). Hearthloom never runs it or hands it
  work: it calls in with its own key, which reaches only `/mcp`, reads
  what you chose (everything except health is the suggestion for a
  general assistant; never the vault), proposes memories for your
  review only if you allow it, and uses Ask (restricted, below) only if
  you allow that too. The key is shown once; stopping or revoking the app
  cuts it off at once.
- **Connected apps can sign in with OAuth (ChatGPT, claude.ai).** On a
  node whose `HEARTHLOOM_DASHBOARD_URL` is an https address, an app can
  sign in instead of holding a key: each connection gets its own
  pre-registered OAuth client (an ID and a secret, the secret shown once),
  you approve each sign-in on your node's consent page in your signed-in
  browser, and the app's tokens stand for the connection's key — its
  limits, its stop switch, `/mcp` only. ChatGPT always signs in this way;
  Claude does wherever OAuth is on; Claude Code, Codex and other clients
  use the key unless you ask (`--sign-in oauth`). Replacing a connection's
  key keeps its client (the app signs in once more, nothing to paste),
  and `--new-client` makes a new secret. Someone without the app's secret
  or your sign-in can't use up the app's or your sign-in attempts: only
  requests that authenticate count against a client, and your own browser
  is never told to wait. The README has the steps for ChatGPT. Schema v84.
- **Ask for limited keys.** A key limited to some areas or compartments,
  or bound to an agent, may now hold the Ask grant. Its questions run in a
  restricted Ask: search, recall, traverse and memory reads only, under
  the key's own limit, with a prompt that holds nothing from the record,
  every result and citation checked again, and no hand-offs. It can carry
  on only conversations it started (a key's by its own id, so two keys of
  one name never share one). When its limits narrow, an earlier answer
  that drew on what it may no longer read is left out of the
  conversation, and so is every answer after it.
- **An `ask` tool over MCP**, for keys with the Ask grant and the owner, on
  a node with an AI provider: a question in, a cited answer and a thread to
  follow up out, within about 45 seconds (MCP clients drop slower calls).
  While it waits for the model it doesn't hold up the node's other
  requests, and a model call cut off at the time limit still shows in the
  usage ledger (as cancelled).
- **`check: file <path> any-age`.** A file check normally passes only for a
  file written since the task was made, so a file an earlier run left
  doesn't count. `any-age` lets a file already there count too, for work
  whose right outcome can be "already fine, nothing to change" or tools
  that keep a file's old date (unpacking an archive, `cp -p`, `rsync -a`).
  A node older than this ignores `any-age` and keeps the stricter rule.
- **Publishing tools in the CLI.** `hearthloom ember keygen` makes a
  publisher key (the private part goes to `~/.config/hearthloom/publisher.key`,
  a file only you can read, never replacing one; `ember pack` refuses a
  folder holding a private key file), and `hearthloom ember sign <zip>` prints the release
  record a registry takes: name, version, scopes, sha256 and the Ed25519
  signature every node checks. Keys from the older `ember-sign` tool work
  as they are, and signatures are byte-for-byte the same.
- **The registry protocol is published** in `docs/registry-protocol.md`:
  discovery, the read API, the signatures, and newer optional files —
  root-signed registry keys, a signed expiring snapshot, signed removals
  and per-version approvals — that a registry may serve and older nodes
  ignore.

- **An update signed by someone else needs your eyes.** The node
  remembers which key and publisher signed each ember it installed, and an
  update signed with another key, naming another publisher, or carrying no
  checked signature at all (a sideload or rollback) is shown as such and
  needs review: a scripted `--yes` refuses it (exit 4,
  `needs_review`) unless `--accept-changes` is given.
- **Registry keys are pinned.** The public registry's root key is built
  into Hearthloom: its signed key list must verify under it (or under a
  root a verified list added), must not have expired or gone back, and
  must name the key its approvals are signed with. Another registry's
  approval key can be pinned with `HEARTHLOOM_REGISTRY_KEY` (hosted images
  set it); without a pin the consent screen says the key isn't pinned.
- **Registry addresses have one spelling**, and a request naming `public`
  while no public registry is set is refused rather than sent elsewhere. A
  hosted instance installs only from the registry it was set up with, and
  `HEARTHLOOM_REGISTRY_KEY` holds for every registry a node uses.
- **Snapshots, removals and per-version approvals.** From a registry
  pinned by its root key (the public registry), every file an install
  reads must match the registry's signed snapshot, which must not have
  expired or gone back; a version the registry withdrew, or one signed with
  a key it revoked, is refused; and the consent screen says
  "reviewed by a person at the registry" only when a signed per-version
  approval says so. A pinned registry that publishes no snapshot or
  removals list counts for nothing. A hosted instance whose registry
  approves versions for hosted use one by one installs only those (signed
  with `HEARTHLOOM_REGISTRY_KEY` when it's set). Nothing installs from a
  pinned registry whose keys don't check out, or whose published removals
  list doesn't verify, matches the snapshot, or is older than one already
  seen. Once a node has verified the public registry's key list, the root
  keys that list names are the ones it trusts — a rotated-away root,
  built-in or not, no longer counts — and the CLI installs from it through
  the node, which remembers what it has seen.
- **Removals reach installed embers.** Once a day (☰ → Settings →
  Ember removals, on by default while an ember registry is set) and on
  `hearthloom ember check`, the node reads its registry's signed removals
  list: a blocked version installed here — or one signed with a key the
  registry revoked — is switched off and what it brings stops being used,
  its data kept, and you're told; a withdrawn ("yanked") one is only told
  about. On your own node each removal is acted on once, so you can switch
  it back on; a hosted instance never runs a blocked version.
- **Retired and revoked publisher keys.** A registry may list a
  publisher's `retiredKeys` (still good for releases published before
  they were retired, so a key change doesn't strand older versions) and
  `revokedKeys` (good for nothing).

- **Codex (OpenAI) as an agent.** Add it on ☰ → Agents like Antigravity:
  it runs on this Mac, in a folder you choose, through the Agent Client
  Protocol. Hearthloom runs it only from a vetted install —
  `scripts/install-codex-acp.sh` downloads exact versions of the adapter
  and of OpenAI's Codex, checks their hashes and OpenAI's signature, makes
  the files read-only, sets up Codex's own settings folder
  (`~/.codex-hearthloom`) and prints the one sign-in command you run
  yourself — and checks the files again before every run. Every file
  change, network use and command outside Codex's sandbox asks you; other
  commands run without asking inside Codex's read-only, no-network
  sandbox, which can read any file your account can, so its tasks count as
  having read outside words from the start. Approving one of its command
  cards runs that command outside the sandbox, so it is decided as
  "anything else" and the card says so. It never runs in a folder holding
  a `.codex` folder, nor in any mode but Codex's read-only one (a switch
  reported at any point, even while a model is being chosen, ends the
  run), nor unless its `config.toml` holds every vetted setting (it may
  add a model choice, and keep the sign-in in the keychain instead). Its
  calls are judged by the harness the run started on, whatever the agent
  is switched to meanwhile. The Agents page's test lists what it found,
  one line each, including whether you're signed in. Codex offers no "no,
  go on" for a command or an edit, so a request you refuse ends its task,
  and the task says which request it was and what Codex had said. Not
  available on hosted nodes.
- **Agents that speak the Agent Client Protocol end with everything they
  started.** At the end of every run Hearthloom cancels the session, gives
  the agent a few seconds, then kills every process it started — also
  ones it started in sessions of their own, which used to outlive it. What
  it starts is noted every second while it runs, so a process orphaned
  mid-run is found too (one that leaves its parent within the second can
  still slip by).
- Saving an agent from the dashboard keeps the program paths the form
  doesn't show (set through the API), instead of wiping them.

### Fixed
- `hearthloom ember pack --out name.zip` (a file name with no folder)
  failed with "No such file or directory".
- The standing-order form on ☰ → Agents showed every schedule and trigger
  field at once; it now shows only those the chosen schedule and trigger
  use.
- A link to a memory (`#/episode/<id>`, as in MCP search and fetch
  results, notes and the About page) opened the Desk; it now opens that
  memory.
- A connected app was offered as the agent for a recipe or a fetch-then-act
  chain, and counted as an agent on a task card that found none to take
  it; Hearthloom never runs one, so it is left out of all three.

### Changed
- **Search filters on the node.** The gallery and `ember search` filter a
  registry's list by the words searched (and, on a hosted node, by what's
  approved for hosted instances) themselves, so a registry served as
  static files works too.
- **"Registry-approved", not "registry-reviewed".** A registry's
  countersignature says it approved those exact bytes, not that a person
  read them, and the dashboard and CLI now say so.
- **The registry setting is split in three.** `HEARTHLOOM_EMBER_REGISTRY`
  picks where the ember gallery, search and installs come from (`public`
  names the public ember registry), `HEARTHLOOM_UPDATE_CHANNEL_URL` where
  the host checks for updates, and `HEARTHLOOM_RELAY_URL` where the shared
  Google sign-in client and the ember sign-in relays live. Each falls back
  to the older `HEARTHLOOM_REGISTRY_URL`, so nothing changes for a node
  that sets only that; a node can now add a public gallery without moving
  its updates or sign-in relays. The CLI's `--registry` takes `public` too.

### Security
- serde_json updated (1.0.157), clearing RUSTSEC-2026-0649, RUSTSEC-2026-0650
  and RUSTSEC-2026-0659 (among them a stack overflow when parsing untrusted
  JSON).

## 0.5.102 — 2026-11-30

Agent recipes and checks, embers that bring recipes and skills, tool
servers and skills for agents, an ACP bridge with Antigravity (Gemini) as
its first harness, and Ask suggesting recipes, plus ember rollback, pin
and a tighter consent rule. A node's database moves from schema v81 to
v83 when it first starts.

### Added
- **Agent recipes.** A recipe is a task or standing order you fill in each
  time: a note you write (☰ → Agents → recipes, or `hearthloom agents
  recipes new`) with fields, the kinds of action it asks for, the agent
  it suits and how to check the work. Fill in its fields and **draft**: the
  draft shows everything a run would make — the agent and why, what it
  will be told (characters you couldn't see marked), what each kind of
  action meets under that agent's rules, its checks — and makes nothing.
  **Make it** makes exactly that, decided like any task: a recipe grants
  nothing, and an action the agent's rules never allow refuses it. Only
  you write recipes; an agent's edit turns one back into a plain note.
- **Embers that bring recipes and skills.** An ember's manifest can list
  agent recipes and Agent Skills (`contributes`); one that carries only
  that text installs with no key. Nothing it brings reaches an agent until
  you adopt it, at the text it holds now (☰ → Agents, `hearthloom ember
  adopt`); an update shows a diff of the text, and a changed text needs
  adopting again. A task from an ember's recipe is its publisher's words:
  every action it takes asks you first, and it makes no standing order —
  unless your node checked its release signature under a publisher key you
  registered as your own (`hearthloom ember own-keys`, by public key or
  fingerprint). The schema moves on to v83.
- **Tool servers for agents.** Register an MCP server Hearthloom starts
  over stdio (☰ → Agents → tools, `hearthloom agents tools add`) and grant
  it to a Claude Code agent: Hearthloom starts it inside the sandbox (writes
  only to a scratch folder, the data home hidden, no network unless you
  allow it) with none of the run's secrets. The run sees the tools you
  granted, as they were when you granted them (a server whose tools changed
  offers nothing until you grant it again). Every call is decided by your
  rules, under the kinds of action you say the server's calls are, and what
  it answers is fenced and taints the task, so every later action asks you
  first. A recipe can name the tools and skills it needs (`tool:`,
  `skill:`), and a draft says what the agent isn't given. Adopted ember
  skills reach a run the same way (`hearthloom agents skills grant`).
- **Antigravity (Gemini) agents.** A new kind of agent: Google's Gemini
  coding agent, run on this Mac through the Agent Client Protocol (`agy
  acp`, its terminal sandbox on). Every permission it asks for is decided
  by your rules — answered with its own "allow once" or "reject once",
  never "always" — and a stop ends it and everything it started. It reads
  and runs its own hooks without asking, so it is "partial": its tasks
  count as having read things you didn't write from the start, and every
  action asks you first unless you turn that rule off.
- **Rolling an ember back, and pinning one.** An upgrade keeps the version
  it replaced; `hearthloom ember rollback <name>` installs it again through
  the usual consent screen. `ember pin <name>` keeps an ember where it is
  (`ember update` passes it by). `ember contributions --search <words>`
  finds what installed embers bring.
- **Script checks.** A recipe can check a run's work with a script of
  your repository, at the exact commit you name (`check: script
  verify.sh @ <commit>`). Its machine reads that commit from git and runs
  it in a sandbox that can read the working folder but write none of it,
  with no network and no secrets; exit 0 passes.
- **Ask suggests recipes.** Ask can list your recipes (and the ember
  recipes you adopted) and suggest one, filled in from what you said: a
  button opens its fields for you to check, shows the draft, and only
  your "make it" makes anything.
- **Acceptance checks.** A task or standing order can carry checks, fixed
  when it's made: a file its run must leave in its working folder, not
  empty, and questions for you. When a run ends well its node checks the
  files and asks you the questions; a failed check tells you, and a
  standing order's run escalates as a failed run does. What a run says
  about itself never answers a check. Give an order checks by hand with
  `hearthloom orders checks <order> --check "file report.md"`; see them,
  and answer yours, on ☰ → Agents or with `hearthloom agents checks`.

### Security
- **An ember's key is never the owner's.** An ember may be granted
  `read`, `ingest` and `notify` together, the set a paired phone holds,
  and was then treated as the owner's own device: what it ingested could
  keep the owner's trust, and the owner-only routes within its reach let
  it through. Every owner check now refuses a key minted for an ember,
  whatever it holds. Embers holding fewer scopes were never affected.
- **An ember's `read` key reaches only the record's read routes**, now a
  list of what it may read (search, recall, entities, episodes, the
  timeline, the Desk) rather than a list of what it may not. New routes
  are closed to embers until added, and a few owner views that the old
  list missed (the change log, the node list, retirements, Ask's history,
  the sharing views) are out of reach.
- **Every ember consent screen shows what an upgrade changes** — scopes
  added and dropped, a program it now starts, files it now publishes,
  pages added and removed — in the CLI and on the dashboard's update
  button. An unattended upgrade (`--yes`) never takes a program where none
  ran or new public files without `--accept-changes` (exit 4,
  `needs_review`). Registry installs and `ember update` follow the
  path-install rule and exit codes: `--yes` grants only what `--grant`
  names (a first install from a registry with `--yes` used to grant
  everything asked for, and an update's wider scopes now wait for
  `--grant`); an update settles each ember on its own.
- **A registry package must be what its release signed**: a package whose
  manifest gives another name, other scopes or another version than its
  signed release is refused, on the CLI as on the node.
- **Ember pages load and send only to their node**: fetches, scripts,
  stylesheets, images, fonts, media and forms to another site are refused
  (inline script and style still work). A page that loaded a script or
  font from another site needs to carry it instead.
- **A switched-off ember's key reaches nothing** until it's switched on
  again.
- **Two owner views need the owner**: the list of deleted tasks (it held
  private ones) and the Privacy page's note counts were readable with any
  `read` key.

## 0.5.101 — 2026-11-29

Agent orchestration, plus a round of import, mail and privacy hardening.
A node's database moves from schema v66 to v81 when it first starts. An
agent with an envelope, a fetch task or a chain moves to another node only
once that node runs 0.5.101 too.

### Added
- **Agent orchestration.** Your agents can work side by side, supervised
  in one place (README → "Agent orchestration"; `docs/agent-surface.md`).
  - **A clearance for each agent:** what it may read of your memory
    (everything but the vault, chosen life areas, sources and Projects, or
    nothing), who it may message and which boards it may use. Content
    carries labels, and one flow check keeps anything from going where its
    labels don't allow. New agents start with no memory access; agents you
    already had keep what they could read.
  - **Charters:** a role, what the agent is good at, a monthly budget with
    alerts at 80% and 100% (holding new tasks at 100% is optional), and
    whether Ask may hand it work. Runs on a Claude subscription count
    toward the budget at what the same tokens would cost through the API.
  - **Envelopes for Claude Code agents:** the working folder, other
    folders it may write, the network (none, an allowlist or open), named
    secrets and a sandbox, enforced by the run's own settings. A working
    folder's own hooks are turned off in every run. A fetch task reads
    only its own scratch folder and what its envelope allows.
  - **Standing orders and procedures:** work an agent does on a schedule
    or a trigger, on its own machine, decided by the same rules as
    anything Ask hands over. Reports are filed as the agent's memories,
    never as your words. A procedure runs a script from the agent's git
    repository with no model call, always the commit you approved.
  - **Messages, talk lists and boards,** through one small tool set
    (`inbox`, `send`, `board`) that only an agent's own key sees. Reading
    another agent's words counts as reading text you didn't write.
  - **Supervision:** the roster, the Desk's "your agents" card, and a stop
    switch that cancels an agent's unfinished tasks, declines its waiting
    approvals and pauses its orders, on every node.
  - **Ask as coordinator:** Ask can find your agents, see what they're
    doing, hand them work and draft a plan across several of them on a
    board.
  - Commands: `hearthloom agents clearance|charter|envelope|roster|stop|start`,
    `hearthloom orders …`, `hearthloom inbox|send|board`.
- **"This source is mine."** Name the git repositories and Substack
  publications that are yours, and their words count as yours again.
- **Owner repairs** (`hearthloom repair …`) correct memories earlier
  versions stored wrongly: mail left encoded, events holding their alarm's
  text, mixed-branch ChatGPT transcripts, health days with mixed units,
  growing-source days and inflated photo days. Every run can be undone, and
  runs sync to your other nodes.

### Changed
- **Days and sessions that grow keep their fullest copy.** Chrome days,
  iMessage chat-days and Claude Code sessions are read once they've
  settled, and a later, fuller read takes the earlier one's place on every
  node.
- **Mail is stored decoded.** Gmail connections have deadlines, so they
  can't stall a node; a network blip is no longer taken for a wrong
  password; and mail whose labels change later (starred, say) is picked up.
- **Calendars import recurring events** and skip an event they can't read
  instead of failing the file. Time zones resolve from IANA or Windows
  names. Health data is added up in one unit per metric.
- **Imports:** ChatGPT exports keep media in each conversation's own
  folder and honour "do not remember" on every route. Two imports of one
  kind can't run at once.

### Security
- Git commits and Substack posts count as other people's words until you
  say the source is yours.
- Saved credentials are dropped from git remote addresses.
- Archives unpack in-process with the same checks on every platform: only
  plain files and folders inside the target, within the disk space left.
- Raw SQL (`/v1/sql`, and Ask's `sql` and `map`) reads only tables
  classified for it, enforced by SQLite's authorizer.
- Raw files and notes are read only from inside the home folder.
- A restore refuses SQLite side files (`-wal`, `-shm`, `-journal`).
- SQLite updated (rusqlite 0.41.1), clearing RUSTSEC-2026-0459.

## 0.5.100 — 2026-11-10

### Changed
- **You see everything you approve.** When an agent asks to do something,
  its card now shows the whole of what it would run (it used to show the
  first 300 characters), field by field, and for a task, everything the
  agent will be told. A very long action keeps its reason and says how
  much is left out.
- **Hidden characters show up, and stay away from models.** Characters
  that draw nothing or reorder text (zero-width spaces, Unicode tag
  letters, direction controls) are shown as marks such as ⟦U+202E⟧ on
  approval cards, with a count. Everything Hearthloom sends to a model,
  including Ask, mail sorting and drafting, agent tasks and what
  agents read through MCP, leaves them out. Your records keep every
  character as it arrived.
- **One way of keeping other people's words in their place.** The
  boundaries around email in mail sorting and drafting now use the same
  check Ask uses, which catches every spelling of a closing tag.
- **Pictures from other sites aren't loaded by themselves.** A web image
  in a note shows as a link that opens it, and a friend's avatar at a web
  address shows their initials. Upload a picture to your own card to
  show it. The page no longer loads images from the web at all.
- **Hermes and OpenClaw tasks ask first.** Hearthloom can't see what those
  agents read, so from the moment one of their tasks starts, every action
  they ask about waits for you.
- **Restoring an export brings back only what an export holds.** Settings
  files, keys and anything an export leaves out are skipped. The settings
  in `config/` come back beside the node's own, as `*.restored` files, for
  you to look at. On a hosted Hearthloom, restored embers come back off.
  Install them again from the gallery, and their data is still there.
- An ember starts only a program inside its own package, and a hosted
  Hearthloom runs Claude Code only from where it is installed, not from a
  path an agent's settings name.

## 0.5.99 — 2026-11-06

### Changed
- **Your other machines hear about a change at once.** When something a
  machine says about itself changes — a calendar connected, a mailbox
  added or its watch switched off, a new version after an upgrade — it
  now tells your other machines straight away, and they sync within
  seconds instead of at their next five-minute check. Readings that
  change by themselves (free space, archive sizes) don't count, and a
  machine sends at most one such notice a minute.

## 0.5.98 — 2026-11-06

### Added
- **Several mailboxes on one node.** Connect a personal Gmail and a Google
  Workspace address (or more) — each with its own app password, its own
  live watch and catch-up, and its own live archive, so one mailbox never
  moves another's progress. A mailbox you already had keeps everything as
  it was: nothing is pulled again, and an older build still reads it if
  you roll back. The Integrations card lists every mailbox with "add
  another mailbox"; `hearthloom gmail connect <address>` adds one, and
  `status`, `watch` and `disconnect` take the address.

- **All of your addresses count as yours.** Mail from any connected
  mailbox, or from an alias you list on one (`hearthloom gmail set
  <address> --aliases …`, or "also yours here" on the card), is your own
  mail: it never opens a "waiting on you" thread or reaches an ember, and
  replies never copy your other addresses.

- **Replies come from the address they were written to.** A draft goes
  into the mailbox the message arrived in, from the address the person
  wrote to when it's one of yours — mail to an alias is answered from the
  alias.

- **Searching mail covers every mailbox.** Ask's `gmail` source searches
  them all at once, newest first, and says which mailbox each message is
  in.

### Changed
- **Embers see an added mailbox only when you say so.** Embers that watch
  mail keep seeing your first mailbox; a mailbox you add stays out of their
  view until you tick "embers that watch mail see it" (`hearthloom gmail
  set <address> --embers on`).
- **Each email is sorted, and each draft written, once.** With several of
  your machines watching mail, the one that watches a mailbox (the first
  of them) sorts its threads and writes its drafts; before, every watching
  machine sorted everything.
- **Gmail links open the right account.** "Open in Gmail" and "open
  Drafts" go to the mailbox the mail belongs to, not to the first account
  signed in to the browser.

### Fixed
- **A refused password is no longer retried in the background.** When
  Gmail refused a sign-in, the live watch stopped, but the six-hourly pull
  and the mail search kept trying the same password — which risks Google
  locking the account. Now nothing tries a refused mailbox until you save
  its password again.
- **An ember watch that can't be read matches nothing.** A watch this
  version can't read (one written by a newer version, say) used to match
  every message instead of none.
- **The archive mover never takes a live mail archive** of any mailbox.

## 0.5.97 — 2026-11-06

### Changed
- **Calendar setup takes the file Google gives you, and checks it.**
  `hearthloom calendar setup` (and the Integrations card) accepts the
  client JSON Google lets you download — pasted whole, dropped into the
  terminal, `--file`, or chosen on the card — or the secret alone, which
  keeps the client ID already saved. Before anything is saved, Google is
  asked whether the ID and secret belong together; a wrong secret, an
  unknown client, a Web-application client or the ID pasted twice are
  turned away with what to fix. A different client forgets the old
  sign-in. `hearthloom calendar status` shows the client ID.

- **Connecting suggests the right account and refuses a calendarless
  one.** `hearthloom calendar connect` (and the card) says to sign in with
  the account whose calendar you use and asks Google to suggest the Gmail
  account the node reads; an account without Google Calendar (a Workspace
  admin account, say) is turned away at once, by name, instead of failing
  every read afterwards.

- **No Google Cloud project needed.** A node that uses a registry signs
  in with Hearthloom's shared Google client, which the registry publishes
  (`/.well-known/hearthloom-oauth`); your own client (`calendar setup`)
  still wins. A sign-in remembers which client made it, so either keeps
  refreshing.
- **Signing in finishes by itself** when the browser is on the same
  machine: the node listens on a loopback port while the sign-in waits.
  A browser elsewhere still pastes the address. On a hosted node, connect
  is one click: Google returns through Hearthlaunch, which passes the
  one-time code to your node and keeps nothing.
- **Drafts offer times in the other person's zone** when their message's
  Date header puts them elsewhere ("9:00 AM Halifax time (5:00 AM UTC−8)").

### Added
- `hearthloom calendar reset` (and "forget the client" on the card):
  forgets the Google client and the sign-in on this node.
- `hearthloom calendar link https://…`: your scheduling page (Calendly,
  Cal.com, Google appointments), offered in drafts beside free times.
- Ember scope `calendar.availability`: free windows only, never what an
  event is (`GET /v1/plugins/self/calendar/free`).
- `POST /v1/plugins/self/oauth/relay`: one redirect address an ember can
  register with a provider for every node; the relay forwards the sign-in
  to the node (hosted: from any browser; local: same machine).

## 0.5.96 — 2026-11-06

### Changed
- **Keys do what their scopes say, everywhere.** Through MCP, `read` (or
  `mcp`) reads; proposing a memory for review needs `mcp` (or `write`);
  adding a task or note straight to the Desk needs `write`. A write by any
  key that isn't yours — through MCP, `/v1/ingest` or a device feed — is
  recorded under the key's own name (`agent:key:<name>`), whatever actor
  the request names; your own keys and the paired phone are unchanged.
- **The first login needs a one-time setup code.** A node with no login
  keeps one in `~/.hearthloom/setup-code`; the first-run wizard fills it
  in on the machine itself, and `hearthloom auth setup-code` prints it for
  setting up from another computer (`scripts/bootstrap.sh` reads it). A
  hosted node's first login comes from its provisioner.
- **The dashboard keeps no API key in the browser.** "Use in this browser"
  became "sign in this browser": the key is traded for a session cookie
  the page can't read. A key an earlier version stored is traded the same
  way once and erased. The dashboard only ever requests its own API paths.
- The Docker image's base images are pinned by digest (Dependabot
  proposes updates).

### Security
The changes above closed four weaknesses. They are described here now
that every hosted node runs the fix (published 2026-11-06); if you run a
node yourself, upgrade it to 0.5.96 or later.
- **A read-only key could write through MCP, and a write could name its
  own author.** A key holding only `read` could add to the record through
  the MCP server, and a commit was recorded under whatever actor the
  caller gave. Now each MCP tool checks the key's scopes, and the server
  names every writer that isn't the owner. (CWE-863)
- **An ingest key chose who its data was recorded as.** A key allowed to
  send data to `/v1/ingest` or a device feed could have it recorded under
  any actor, the owner's included. Now the server names the writer.
  (CWE-345)
- **The first login went to whoever asked first.** A node with no login
  let anyone who reached it create the owner's account, with no proof
  they controlled the machine. Now it takes the node's one-time setup
  code, or on a hosted node its provisioner's control token. (CWE-287)
- **The dashboard kept an API key in browser storage, and could be led to
  call other paths.** A script running on the dashboard's page could read
  a stored key, and a crafted dashboard link could make the page request a
  path outside its own API. Now no key is kept in the browser, and the
  page requests only its own API. (CWE-922, CWE-918)

### Fixed
- An ember holding a mail permission got no token for its pages.

## 0.5.95 — 2026-11-06

### Added
- **Google Calendar, free/busy only.** Connect it with your own Google
  Cloud "Desktop app" client (`hearthloom calendar setup`, then
  `hearthloom calendar connect`, or the new card on Integrations). The
  sign-in finishes by pasting the address your browser lands on, so it
  works for a machine with no browser. It asks for two read-only
  permissions: when you're busy, and which calendars you have — never
  what your events are. Set your working hours (`hearthloom calendar hours
  --days mon,tue,wed,thu,fri --hours 09:00-18:00 --notice 12`), see when
  you're free (`hearthloom calendar free`), and reply drafts for mail that
  needs a time (or when your words ask for one) now offer two or three of
  your real free times, never a time outside them.

### Fixed
- The Desk says why a reply draft waits when none of your machines
  watches Gmail, instead of "drafting…" forever.

## 0.5.94 — 2026-11-06

### Added
- **Reply drafts, without Google sign-in.** "draft a reply" on each email
  waiting on you (or `hearthloom mail draft <thread> --say "yes, but next
  week"`): the machine that watches your Gmail writes the reply from the
  thread and your words, and saves it in your Gmail Drafts, threaded under
  the message, through the connection it already has. Nothing is ever
  sent, and no other message is touched: you review, edit and send it from
  Gmail. Asking again adds another draft. Where it needs something only you
  know, the draft leaves a [placeholder] and the Desk lists them. Your own
  drafting rules: `hearthloom mail rules add plain "Sign as Sam; keep it
  short" --action draft`. Private mail gets no draft.
- **Embers can leave a reply draft** (`mail.draft`, alongside `mail.watch`):
  only for mail their watches matched, only to its sender, at most 20 a
  day; you're told when one lands in your Drafts.

## 0.5.93 — 2026-11-06

### Added
- **Embers can watch your mail, with your say over how much they see.**
  A new permission, `mail.watch`, shown when you install an ember: it can
  ask to hear about mail from certain senders or domains, with certain
  words or labels, or that the sorter called an opportunity, a reply
  needed or a time to settle. Each match reaches that ember alone. By
  default it sees who sent it, the subject and the first 300 characters;
  `hearthloom mail embers` changes that for every ember or one (just the
  sender and subject, a longer snippet, or the whole text), and the change
  applies to what's already waiting. Private mail never reaches an ember,
  even mail that became private after it matched. Matches follow the
  ember to whichever of your machines runs it.

### Changed
- The mail sorter knows today's date: calendar notices that only report
  something (an update, a cancellation) and anything about a time already
  past are "just so you know", not "settle a time".

## 0.5.92 — 2026-11-06

### Added
- **"Waiting on you": the mail that needs you, on the Desk.** New mail
  from people (Gmail's Primary category, and replies in threads you're
  part of) becomes a thread; on the machine that watches Gmail, a model
  with no tools at all sorts each new thread — needs a reply, a time, or a
  look; just so you know; or nothing — and must quote the words that
  decided it, or the thread is only "just so you know". Threads that need
  you appear at the top of the Desk with those words, a due date when the
  mail names one, and done / not needed / open in Gmail. Your reply moves a
  thread out; a new message brings it back. On your own machine the
  sorting runs on Claude Code (your subscription, through the Claude
  account pool); on a hosted node it uses the node's AI key. The first run
  reads the last two weeks of mail, so what already waits shows up at once.
- **Mail rules, in your words only:** by sender, domain, subject or
  mailing list (decided before any model), and plain-language rules the
  sorter follows. Mail can never write a rule.
- Mail a privacy rule covers never goes to a model and stays hidden while
  the vault is locked. Ask can answer "what's waiting on me?".
- `hearthloom mail` (threads, done, not-needed, set, rules, triage), all
  with `--json`. Schema v63.

## 0.5.91 — 2026-11-06

### Fixed
- **Goals stopped trading places between your machines.** With two
  machines syncing through the hosted one, every sync cycle rewrote your
  goals there: each goal's watch progress (which of that machine's own
  records it has checked) changed without the goal looking any newer, so
  each machine's copy replaced the other's, over and over — and a goal
  could skip or re-check records by another machine's numbers. Watch
  progress now stays on each machine, goals carry a real "changed at"
  (schema v62) so an edit wins by time, and two copies changed at the same
  moment settle on the same one everywhere. A column a machine doesn't
  know yet no longer fails its whole sync.

### Fixed
- **Building needs Rust 1.98 or newer since 0.5.87, and now says so.**
  The workspace declares it (`rust-version`), and `scripts/install.sh`
  updates an older toolchain through rustup before building (without
  rustup, it says what to do) instead of stopping on a dependency error.

## 0.5.90 — 2026-11-05

### Added
- **Mail archives live on an always-on machine of yours, by themselves.**
  A Takeout imported on a laptop no longer stays where it landed, and no
  file is ever copied by hand: the node that keeps archives — the
  always-on machine with the most room (a home server before the hosted
  node), or the ones you choose with `hearthloom node --archives keep` —
  brings each archive in through your hub, in checked 4 MB pieces, and
  picks up where it stopped after a sleep, a restart or a dropped link.
  Once it has it, the machine it came from stops offering its copy and
  tells you it can be deleted (`hearthloom source forget <name> --delete`);
  nothing is deleted without you. Choosing a second machine to keep
  archives gives a second copy. Ask on any machine reaches it there.
  Only archives that have stopped changing move.
- `hearthloom node` shows which machines are always on, which keep
  archives, and an archive on its way in.
- `hearthloom export --with-archives` adds the mail archives this machine
  holds to a full export.

### Fixed
- `hearthloom node` described the live Gmail mailbox as "counting · headers
  only".

## 0.5.89 — 2026-11-04

### Added
- **Ask searches your whole Gmail mailbox where it lives.** On the node
  where Gmail is connected, a `gmail` source searches the mailbox with
  Gmail's own search (the search box's syntax: words anywhere in a
  message, `from:`, `subject:`, `after:`, `has:attachment`…) over every
  message the account holds, and reads one message at a time — read-only,
  nothing marked read, its own connection beside the live watch. Ask on
  any of your nodes reaches it through your hub, and looks there first;
  the archives are the fallback. No Takeout file has to be copied
  anywhere for Ask to find old mail. Your privacy rules and the vault
  apply to every result, as for the archives.

## 0.5.88 — 2026-11-04

### Added
- **Ask searches mail on all your nodes.** Each node lists the mail
  archives it holds (`hearthloom node` shows them), and Ask on any node
  can search and read an archive another node holds — the home server's
  live Gmail archive from the laptop or the hosted node, the laptop's
  Takeout from the hosted node. The lookup goes through your hub, takes
  a fraction of a second once the other node has heard about it, and runs
  under the privacy rules of the node that holds the mail, with your vault
  as it is where you asked. A node that's asleep doesn't answer, and Ask
  says so instead of waiting.

### Fixed
- The mail text pass logged a line for every new message.

## 0.5.87 — 2026-11-04

### Added
- **Search inside archived mail.** A mail archive's search now covers
  each message's text and the web addresses it links to, not only the
  sender, subject and date — so a link, an account or a portal in an
  invitation can be found. The text is decoded properly (HTML-only mail,
  base64, quoted-printable, other charsets) and indexed in the background
  in small batches; search works on headers meanwhile, and new mail joins
  as it arrives. Measured on 19,560 messages of live Gmail: 12 seconds,
  169 MB. Archives over 100,000 messages (a full Takeout) wait for
  `hearthloom source text <archive> on`, and nothing starts without
  three times the projected size free on the disk; `off` gives the space
  back. Ask is told which archives' text it can search.

## 0.5.86 — 2026-11-04

### Security
- **Mail archives honour your privacy rules and the vault.** Mail kept in
  an archive (the Gmail Takeout, the live Gmail archive) is read in place,
  and those reads skipped the privacy check: a message a rule makes
  private — hidden as a memory while the vault is locked — could still be
  found and read through the archive. Archive searches and reads now leave
  out a message a rule matches (its text included) or whose memory is
  marked private, while the vault is locked, and say nothing about what
  was left out. Searching an archive is now for you only: ordinary keys and
  embers' keys can no longer search it.

### Fixed
- **Ask no longer ends with "(no answer)".** When it ran out of lookups
  and its last reply asked for one more, everything it had found was
  thrown away. It now asks once more for an answer, and if none comes,
  says so and lists where it looked.

### Added
- **"Keep looking"** under an answer Ask didn't finish: it carries on in
  the same conversation, skipping the searches it already did.
- Ask is told what each mail archive holds (about how many messages,
  which months) and how to search mail: which mail is in the record with
  its full text, that archive search matches sender, subject and date but
  not the text, and that invitations come from the service, not the
  person.

## 0.5.85 — 2026-11-04

### Added
- **Claude accounts for agents.** Say how much of your Claude account's
  5-hour and weekly limits agents may use (in the Claude Code agent's
  setup, or `hearthloom agents accounts`); a task that would go past it
  waits, says why, and starts when the window resets. With more than one
  subscription, "add an extra account to pool…" adds another (signed in
  through Claude Code's own sign-in; Hearthloom never sees it), and agents
  can move on to the next account at a limit, in your order — off until
  you turn it on. A run that runs out part-way starts again by itself if
  it had only looked at things, and stops and says so if it had changed
  something. An optional fallback to this node's API key (billed) is off
  by default. Agent runs now appear in the usage ledger (☰ → Spend), at no
  cost when a subscription paid for them.

### Fixed
- A Claude Code run that ended without a result was reported as finished;
  it now counts as failed.

## 0.5.84 — 2026-11-04

### Security
- **Programs Hearthloom starts no longer see its secrets.** The daemon
  keeps its sealed settings in its own environment, and a Claude Code
  agent run (with every command it ran) and an ember program on a hosted
  node inherited all of it: the AI provider's key, the Gmail app password,
  agents' keys, and on a hosted node the secrets that sign the owner in.
  They now start with only the basics (PATH, HOME, user, locale, clock)
  plus what they're given on purpose. Embers on a Mac, which launchd
  starts, were never affected. A side effect fixed with it: an agent run on
  a node with an Anthropic key used that key instead of your Claude
  subscription.

### Added
- **Install an ember you built from the command line.** `hearthloom ember
  install <folder-or-zip>` shows the dashboard's consent screen for an
  unreviewed ember and asks. Scripts answer with `--yes` and name the
  scopes they trust it with in `--grant`; an upgrade keeps what the
  installed version holds, so `--yes` alone covers it unless the new
  version asks for more — then it installs without the extra, warns, and
  prints the command that grants it. Distinct exit codes and a `--json`
  `status` tell a script which case it hit (see docs/cli.md).
- **The rest of the embers card as commands:** `ember enable`, `ember
  disable`, `ember config <name> [key] [value]`, with `--json` (also on
  `ember list` and `ember uninstall`).

### Fixed
- **An upgraded ember's key holds what was granted for the new version.**
  An upgrade kept the key's first scopes whatever it granted: a version
  that asked for less kept the old access, and one granted more didn't get
  it.
- **Ember settings are checked against their declared type** (number,
  true/false, list) when saved, from the dashboard or the CLI.
- **`--url` reaches the node you named.** `query`, `search`, `recall`,
  `entity`, `identity`, `scope`, `index`, `events`, `eval`, `bench`,
  `quarantine`, `source`, `intent`, `consolidate` and `daemon status`
  ignored it and asked this machine's node. `ingest`, `logs` and `ember
  logs`, which read this machine's files, now refuse it.
- A hosted node's refusal of an unreviewed ember says why in plain words.
- `ember pack` no longer needs the `zip` tool.

## 0.5.83 — 2026-11-03

### Fixed
- **Only real dates are shown in the per-source lists.** A few memories
  carry something other than a date in their time field (an import's
  "game-devel", a photo dated year 0000); BRAIN.md and Ask's source list
  printed the first ten characters of it. They now show a date only when
  it is one, and nothing otherwise. (0.5.82 reached only one node.)
- **BRAIN.md lists up to 30 sources** (was 20), so a small source like an
  ember's isn't folded into "and N more" on a typical record.

## 0.5.82 — 2026-11-03

### Fixed
- **Ask knows every source the record holds.** Ask was told only the 40
  largest source-and-kind pairs, so on a large record a small source —
  minidash's 33 house readings among a quarter of a million memories —
  never made the list, and Ask said it didn't track that. It now gets one
  line per source (count, kinds, date span), every source up to 60.
- **BRAIN.md says what each source holds** ("## Sources": counts, kinds,
  date spans of live, non-private memories), for agents that read it.
  Source and kind names chosen by embers and importers are shown only when
  they're plain identifiers; anything else is counted, never printed.
- **Connecting Gmail takes effect at once.** The watch noticed a new
  connection only on its once-a-minute check, and said "not connected"
  meanwhile; it now starts within a second, and shows "starting" until it
  does.
- **A failed Gmail connect is logged with Gmail's reason** (never the
  password), in the activity log and the daemon log, so it can be
  diagnosed without anyone pasting the error.

### Added
- **An ember can revise its own memories.** Re-send a memory under the
  same reference with `#r2` (then `#r3`…) and the newer copy replaces the
  older one everywhere — search, Ask, the timeline — on every one of your
  nodes. Only the ember that wrote a memory can replace it: never yours,
  an importer's or another ember's, even under the same name. A memory you
  retired stays retired when its revision arrives.

## 0.5.81 — 2026-11-03

### Added
- **New mail arrives within seconds, not every six hours.** The node where
  Gmail is connected keeps a watch open (IMAP IDLE) and pulls as soon as
  Gmail reports new mail, with a catch-up every 5 minutes in case a notice
  was missed. Same archive, same memories, same dedupe as before — only
  sooner. Works on any node (a hosted node, a home server, a laptop that's
  awake); it pauses while a hosted node is fenced and backs off on errors.
  If Gmail refuses the sign-in it stops, tells you, and waits for you to
  reconnect instead of retrying a bad password.
- **Settings for it**, per node: on Integrations → Gmail (watch on/off,
  catch-up interval, live status) and in the CLI: `hearthloom gmail`,
  `hearthloom gmail watch on|off --every N`, and `hearthloom gmail
  connect <address>` / `disconnect` (the app password is prompted, never
  an argument). The node list shows which node watches Gmail, and the card
  warns when two nodes watch a mailbox.

## 0.5.80 — 2026-11-03

### Security
- **An ember can no longer start a question to Ask.** An ember granted
  `read` could reach Ask's streaming route, which checked no key and ran
  the question as you: it spent your tokens and, through a "do it" reply,
  could hand a task to your agents (sent without approval under the
  "delegate" preset). It saw only the locked view, never private
  material. Ask's routes are now off the ember read surface, and the
  streaming route admits only you — your signed-in session, an admin key
  or your paired phone. Found while auditing the agent layer for email
  and calendar work.

## 0.5.79 — 2026-11-03

### Fixed
- **A memory from before origins were kept now says so plainly.** "How it
  got here", `hearthloom provenance` and Ask said "written by not known";
  they now say who first wrote it isn't known, and which of your nodes it
  came through. (0.5.78 reached only one node before this.)

## 0.5.78 — 2026-11-03

Schema **v61**. Update every node in the same release: the origin of
each memory travels between your nodes with it.

### Added
- **How it got here.** Every memory now says who first wrote it (an
  import, you, your phone, an agent), on which of your nodes and when,
  who let it in when someone else proposed it, and the route it took
  between your nodes to reach this one (MacBook → Cloud → Mac mini).
  Expand a memory in the Day view or Memories, run
  `hearthloom provenance <id>` (`--json` too), or ask Ask where something
  came from: it now sees the origin when it reads a memory.
- **Agents leave a trail.** An agent's task keeps everything it read that
  you didn't write (pages, searches, other tools, other people's writing
  in your record) and everything it wrote. A memory an agent produced —
  its result, or a proposal you accepted — names the task; a summary
  lists what it summarised.

### Changed
- **Other people's words are no longer filed as yours.** Message threads,
  browsing history, screen captures, chat assistants' replies, coding
  sessions, calendar invitations (imported or live), scans and media
  titles are kept as *imported*, including everything already in your
  record. Reading them now counts as reading something you didn't write,
  so Ask and agents ask before acting afterwards, and a friend can't be
  asked in the same question after one of them was read.

### Notes
- Memories that reached a node from another one before this release say
  only which node sent them.
- Git commits are still treated as your own words, whoever wrote them.

## 0.5.77 — 2026-11-03

### Security
When a task or a question has read something you didn't write, every
action after that waits for your OK (the taint rule). Four ways around
that rule are closed.

- **An agent that reads the web part-way through a task now asks before
  its next action.** A task's taint was fixed when the task was made. Now
  fetching a page, searching the web, calling another tool's integration,
  reaching a friend's Hearthloom or running a shell command that reaches
  the network taints the task, and every later action waits for you. The
  approval says what it read.
- **An agent reading your record counts other people's words.** When an
  agent's search, recall or graph lookup returns mail, imports or anything
  else you didn't write, its task is tainted, just as a question to Ask
  would be.
- **A friend's answer taints the question.** A hand-off to an agent after
  reading a friend's Hearthloom now asks first, and the rest of the
  conversation counts as tainted. You can still ask that same friend a
  follow-up; passing their answer on to another friend stays blocked.
- **Hermes and OpenClaw are judged on everything they can do.** Hearthloom
  sees little or nothing of what they do inside, so sending them a task is
  now judged on all their abilities, not on what the model said the task
  needs. With the default "ask first" rules nothing changes; under the
  "assistant" and "delegate" presets, sending them a task now asks first.

## 0.5.76 — 2026-11-03

Six rough edges found while setting up a third node, an always-on Mac
that only runs agents.

### Fixed
- **An agent's working folder may start with `~`.** `~/agents/desk-hand`
  was taken as a relative path that never exists, so the agent refused
  every task. A leading `~` now means your home folder: when the agent is
  saved (the card then shows the full path), when it runs, when it's
  tested, and when Hearthloom decides which Claude Code sessions are the
  agent's rather than yours.
- **"Test the connection" tests what the form shows.** It used to check
  the saved settings, so testing a folder before pressing save reported
  a good folder as missing.

### Changed
- **Adding an agent asks for its folder (or address) right away.** The add
  box asked only for a name, and the folder came later under "set up…".
  It now asks for both, a path typed into the name box is taken as the
  folder, and a folder that doesn't exist yet is flagged as soon as you
  add or save.
- **Setup asks "one hearth or two?" first.** Pairing came near the end of
  the welcome steps, after the AI provider, search, mail and phone steps.
  It is now asked right after creating the login, and choosing "I already
  run another node" folds away the steps that node already covers
  (thinking, live mail, the phone). "Show them anyway" brings them back.
- **Ask on a node with no AI provider says where to ask instead.** It
  showed "deep query needs an LLM provider (provider.llm in config)" and
  recorded a failed question. It now names your nodes that can answer,
  links your paired node when it has a web address, and records nothing.

### Added
- **`hearthloom peer pair <address>` and `hearthloom peer unpair`.** Pairing
  needed the dashboard. The key is read from stdin (prompted without echo
  at a terminal), never taken as an argument. `unpair` also retires this
  node's key on the other node when it answers.

## 0.5.75 — 2026-11-03

### Fixed
- **Signing in to a hosted node from Hearthlaunch works again.**
  Hearthlaunch's "Open" signs you in with a form POST from its own site,
  carrying a short-lived token signed with the node's secret. Since
  0.5.71 the node refused every request from another site that carried
  no API key, and that included this sign-in, so the page showed `{"error":"a
  request from another site needs an API key"}`. A hosted node has no
  password you know, so this sign-in was the only way into its dashboard.
  The sign-in now accepts the issuer's token from another site. It still
  refuses a password posted from another site, and every other API path
  still needs a key.

## 0.5.74 — 2026-11-02

### Security
- **A crafted Day-view link could inject markup into the dashboard.** The
  date in `#/day/<date>` reached the page unescaped. The dashboard's
  Content-Security-Policy stopped scripts but not injected HTML. The Day
  view now takes only a YYYY-MM-DD date and escapes it.
- **A crafted Browse link could write into the page's shared objects.**
  `#/browse/__proto__` looked up the view's state through an inherited
  key, and `#/browse/constructor` called the wrong function. Only real tab
  names count now.
- **Only the dashboard can frame an ember's pages** (`frame-ancestors
  'self'`). Before, any site could frame one, become its parent window and
  answer its handshake.
- **An ember's token goes to its frame once, on the first load.** The
  dashboard used to hand it over on every load of the frame, and a frame
  can only be addressed "anyone" (it is sandboxed). So if a page followed a
  link to another site inside its frame, that site received the ember's
  12-hour token and the node's address. No published ember had such a link.
- **An ember page opens only inside the dashboard.** The node refuses one
  opened as a tab of its own, which a site could otherwise do and then
  message the page.
- **Your agents' runs are no longer imported as your own words.** A node's
  idle refresh imports its Claude Code sessions as written by you, and a
  machine that runs agents would have imported their runs too, often with
  web pages or other people's text inside. Text recorded as yours doesn't
  trigger the rule that makes Ask stop and ask after reading something you
  didn't write. Sessions a Hearthloom agent ran, and any in an agent's
  working folder, are now left out; each task's outcome is recorded as
  before.
- **Restoring an export can't write outside the home folder.** The check
  caught `..` but not an absolute name such as `files//etc/x`, which
  replaced the home root when joined.
- **Writing notes and raw content, and fetching from an ember registry,
  check their paths and names.** A note slug or episode date that would
  leave the home folder is refused, and a registry request takes only a
  plain ember name and version.
- **Dependencies patched for RustSec advisories:** zip 9 (three flaws in
  archive extraction functions Hearthloom doesn't call), tract 0.23 (an
  integer overflow in its NNEF model parser; the embeddings it computes
  are unchanged), h2 0.4.20 (unbounded empty DATA frames) and tokio 1.54.1
  (I/O safety). CI now checks `Cargo.lock` against the RustSec database
  when dependencies change and every week.

### Added
- **One handshake for every ember page: `/assets/ember.js`.** A page loads
  the node's script instead of carrying its own copy, and gets a client for
  its storage, files, secrets and sign-in, plus the Dial's window. It
  believes only the dashboard, always calls the node that served the page,
  and opens links to other sites in a new tab. Fixes now reach every ember
  with a Hearthloom release. `hearthloom ember validate` warns about a page
  that listens for messages itself. The plugin guide is rewritten around
  it, and a browser test in CI checks it against the senders it must
  refuse.
- **A switch for whether a node imports its own machine's files**
  (Claude Code sessions, Chrome history, Photos, known repos): on the
  Peering page, or `hearthloom node --imports off`. Useful for a machine
  that mostly runs agents.
- **`hearthloom node`** lists your nodes and their roles, and sets this
  node's name, thinking role and imports switch (`--name`, `--thinking`,
  `--imports`).

### Fixed
- **A third node gets your whole record.** The always-on node never passed
  on an episode it had received from another machine, a rule written when
  every setup had exactly two nodes. With a laptop and a second computer
  both paired to the cloud node, each machine's own memories (and every
  agent's outcome) stopped at the cloud and never reached the other. The
  cloud node now leaves out only what the asking machine sent it, as the
  deletion journal already did, and it serves these pages off its request
  workers, since a new machine's first sync walks the whole record.
- **The cloud node no longer looks offline to your other machines.** A
  node announced itself only when it synced, and the hub never runs a sync
  of its own, so the others saw it as last seen at its last restart. That
  would have misled "auto" thinking and the "waiting for…" card. Every
  node now announces itself every five minutes.
- **An ember's sign-in no longer says your browser blocked it when it
  didn't.** The dashboard opened the sign-in with `noopener`, which always
  reports a blocked window, so the "blocked" link showed every time.
- **Placing a downloaded export works on Linux nodes.** Keeping a copy of
  an export the Downloads card found, or moving one across disks, ran
  macOS's `ditto`, which Linux doesn't have. Other systems now copy with
  `cp -R`.

## 0.5.73 — 2026-10-26

Everything in 0.5.72 (which was tagged but never built into an image),
plus:

### Fixed
- **Container builds work again.** The image build skipped the `eval/`
  folder, but the CLI embeds the example eval suites from
  `eval/examples/`, so building the image failed. `eval/examples/` is now
  part of the build.

## 0.5.72 — 2026-10-26 (tagged, image never built)

Schema **v60** (additive: `movement_observation`, `vehicle_profile`,
`trip_attribution`, `trip_day`). A peer on 0.5.71 ignores the new
movements and vehicles legs; it catches up once it updates.

### Added — your car's drives, and whose they were
- **A movement layer.** Spans of travel from every source land in one
  place: your phone's motion segments, and a car's own drives (sent by an
  ember such as the Tesla one). Embers can post only a vehicle's
  movements, never yours.
- **Whose drive was it?** Owning a car doesn't make every drive yours. A
  new daily pass looks at each of a car's drives: if your phone was in a
  vehicle at the same time, it becomes your trip, with the car's distance,
  energy and route and your phone's own trip folded into it; if your phone
  was on foot or somewhere else, it's someone else's drive, filed under
  the car's scope for other people's drives (family by default) and kept
  off your map and visits. When it can't tell, it asks you on Tend ("Were
  you in the Model Y on Tue Oct 20, 08:10–08:32?"), at most three times a
  week per car.
- **Your cars** (Integrations, under embers): per car, decide from your
  phone, or treat it as always yours or never yours; say who drives when
  you're aboard and who else drives it; choose how other people's drives
  are filed. Saving re-checks past drives at once. Guest Mode drives are
  never yours.
- Where you parked feeds visits: your own drives' start and end points
  join the location observations visits are built from.

### Added — embers can run on hosted nodes
- **Hosted (Linux) nodes now run ember processes.** Until now an ember's
  program only started through macOS launchd, so an ember meant for the
  always-on node ran nowhere. The daemon now starts, restarts (with
  backoff) and stops ember programs itself wherever there is no launchd,
  and starts them again when it boots. Packages can carry one binary per
  platform (`launch` keyed by target, e.g. `x86_64-unknown-linux-gnu`).
- **Public files for embers.** An ember can declare a file it publishes
  at a fixed address under `/.well-known/` (for example the public key a
  carmaker's API checks before it will talk to your node). The install
  screen shows what will be published; only one ember can hold an
  address; nothing outside what an ember declared is served.
- **Encrypted ember secrets.** Embers get a sealed secret store for things
  like sign-in tokens and signing keys. The ember's program can read a
  secret back; its settings page can only set or remove one. Secrets are
  never exported and never copied to your other node. On a node without
  a master key they are sealed with a key file kept on that node (and
  the ember is told so it can say so).
- **Sign-in for embers.** An ember that connects to another service can
  ask you to sign in: the dashboard opens the service's sign-in page and
  the service returns to your node, which hands the ember a one-time
  code. The return address is `/plugins/<ember>/oauth/callback`.

### Fixed
- **Embers never heard the event stream.** The guide promised embers
  hints on `/v1/bus/stream`, but the filter passed events only to peer
  and admin keys. Embers now hear `plugin.oauth` and
  `operational.changed` (hints only, no data).
- **Upgrading an ember left the old program running** on nodes where the
  daemon supervises it; an upgrade now stops it before swapping the
  package and starts the new one. Turning an ember off now stops its
  program before switching off its key, so its last writes land. The
  daemon also stops its embers gracefully on SIGTERM as well as SIGINT,
  while still answering them, so their final flush isn't lost.
- **A hosted node could install unreviewed embers.** Uploading a package
  (or pointing at a folder) skipped the reviewed-and-approved checks that
  installing from the registry applies on hosted nodes. Hosted nodes now
  install only packages the registry verified, unless the node's operator
  sets `HEARTHLOOM_ALLOW_UNREVIEWED_EMBERS=1`.

### Fixed
- The paired phone can set up Quick Capture again: its key may mint a
  SCOPED key (grants, no scopes — always narrower than itself), such as
  the capture key, which 0.5.71's admin-only key management refused. Every
  other key management still needs an admin key or a signed-in session.
- An ember's card on a node where it isn't installed no longer says its
  data syncs here either way: the memories it writes do, its own storage
  doesn't.

## 0.5.71 — 2026-10-24 — first public release

### Security
- **Keys reach only their scope.** A key that isn't the owner's (an admin
  key or the paired phone) reaches only the routes its scopes are listed
  for: `read` the record and MCP, `write` the Desk, `ingest` device feeds
  and proposals, `notify` the bell, `peer` the sync legs. Before, most
  routes checked no scope, and any key — a `notify` key included — could
  mint itself an admin key, install a plugin, start an export, change
  privacy labels or connect a friend.
- **Web pages can't drive a node.** Cross-origin access is granted only
  to requests carrying a key; a keyless request from a page on another
  site is refused, and a node with no login answers keyless calls only at
  its dashboard address (DNS rebinding) — loopback, or the address set in
  the new `HEARTHLOOM_DASHBOARD_URL`, which `scripts/install.sh` now asks
  for. Before, any page a user visited could read and write a node that
  had no login yet.
- **The vault is per viewer.** An unlock belongs to the browser session
  or key that made it; everyone else keeps the locked view, and scoped
  keys are no longer refused while someone else's vault is open. A viewer
  whose vault is locked can't take anything out of it: before, a relabel
  by source could expose a whole source's private records.
- **Proposals can't choose how they land.** Accepting one kept the source,
  kind and trust the proposer wrote; it now lands as an agent-trust
  memory (a registered virtual source's promotion keeps its origin), and
  Tend shows how. Keys other than the owner's and peers' can't ingest
  under the record's own sources or claim the owner's trust or name.
- **Ask:** chart values are escaped (a value echoed from mail or a web
  page reached the page as markup); the system prompt no longer carries
  third-party titles, names or the digest; an acting reply is taken only
  from a reply that is one JSON object; `traverse` taints; every spelling
  of a fence tag inside a result is defused.
- **Agents:** after a task has read content you didn't write, every action
  asks first, whatever the preset.
- **Dashboard:** a Content-Security-Policy (scripts only from the
  dashboard itself; no inline handlers left), `nosniff` and a same-origin
  referrer policy; imported note media (an SVG) is served sandboxed.
- **Mail:** a sender can't forge Gmail labels (live pulls always carry our
  own label header; the archive index keeps the first header).
- **Location and parsers:** map points come only from photo days,
  Facebook posts and a visit's own line, and only from whole lines that
  end with the coordinates — a Messenger line, an event description or a
  calendar location can no longer put a point on your map (points already
  indexed are re-read once and re-derived). Calendar titles, places,
  photo names, Facebook place names and chapter titles are written on one
  line. Workout routes are read only from workouts and only inside the
  archive. Chapter provenance comes from the recorded inputs.
- **Visits:** a calendar event alone is no longer a visit by default; it
  needs your phone or a photo to confirm you were there (one geotagged
  photo is enough). Integrations → Pair a device → "Count a calendar event
  on its own as a visit" turns calendar-only visits back on (it syncs
  between your nodes and applies to days clustered from then on;
  scriptable as `POST /v1/settings/automations {"key": "visits_finalize",
  "calendar_alone": true}`). With it off, visits made from a calendar
  event alone before this release are withdrawn once, on every node: they
  stay in the record as replaced but leave the map and every live view;
  turning the setting on later doesn't bring them back.
- **Notes** record who wrote them: agent-written and imported notes settle
  with their own trust and create no new people, and a friend's forked
  note is the network's. Only ☆-saved questions are Ask recipes — save
  older recipes again. A scoped key minted for one of your own devices
  (the phone's lock-screen capture, a Shortcut) can be marked "My own
  device": its captures and notes count as your own words.

### Changed — self-hosted by default
- A node talks to no outside service unless its owner configures one: the
  ember registry and host-update channel (`HEARTHLOOM_REGISTRY_URL`) and
  the hosting provisioner (`HEARTHLOOM_PROVISIONER_URL`) have no built-in
  defaults. Hearthlaunch is one compatible registry and provisioner. The
  CLI's `--registry` reads the same setting.
- No Claude-specific default model: a blank `HEARTHLOOM_MODEL` lets each
  provider's own tier table decide.
- The relationship classifier names the record's own owner (the identity
  the record knows as "you"), never a fixed name.

### Added — your own eval suites, outside the repository
- `hearthloom eval` reads `~/.hearthloom/eval/<suite>.yaml`
  (`personal-eval` by default, `ask-eval` with `--ask`, any name with
  `--suite`); the first run and `hearthloom init` copy invented examples
  there. Personal-eval cases can be `skip:` templates.
- README → Configuration lists every optional setting.
- `scripts/check-public.sh` scans for secrets and personal data before a
  fork is published; deploy settings come from a gitignored `deploy.env`
  (`deploy.env.example`), and `fly.example.toml` replaces `fly.toml`.

### Fixed
- Self-update refuses a release that publishes no sha256 (it used to skip
  the check), verifies an Ed25519 release signature when
  `HEARTHLOOM_UPDATE_SIGNING_KEY` pins a key, and the dashboard says which
  check it makes.
- A plaintext `~/.hearthloom/.env` written next to an existing
  `.env.sealed` is now merged into it at start; before, it replaced the
  sealed file and every other secret was lost (re-running
  `bootstrap.sh --remote` did this).
- `install.sh` asks before editing your shell profile.

## 0.5.70 — 2026-10-17

Everything in 0.5.69 (which was tagged but never deployed), plus:

### Fixed — a sync loop between the laptop and the always-on node
- Since 0.5.68 a node that pulls the always-on node's tasks, notes and
  goals re-applied every row on every pull and reported thousands of
  changes, which scheduled the next sync ten seconds later — a sync
  every 10–14 seconds, rewriting ~3,000 unchanged rows each time. Rows
  identical to the local copy are now skipped and not counted, so a
  quiet record syncs on the five-minute tick again.

## 0.5.69 — 2026-10-17 (tagged, not deployed)

Schema **v59** (additive: `retirements`, `retirement_rows`,
`summary_inputs`, `entities.hidden_by`, `sources.retired_by`, an index on
edge provenance by episode). A peer still on 0.5.68 ignores the new
retirements leg; it catches up once it updates.

### Added — retire a memory, or a whole source, and undo it
- Any memory can be retired from its expanded card (Day view, Memories),
  and a whole source from Memories → Sources ("retire…"). A preview comes
  first: what the memory fed, in counts (links to people and things,
  connections that lose their support or are withdrawn, goal matches,
  opportunities, map points, galaxy pairings); the briefs and
  opportunities written from it; the people and organisations that
  existed only because of it (hidden, never deleted); the digests,
  weekly reviews and chapter headings that read it, ticked to be
  rewritten (untick any to keep); the about-me beliefs that go back to
  Tend; and what can't be traced. One confirm, one undo.
- A retired memory leaves the whole record — search, Ask, the timeline,
  the galaxy, Relationships, BRAIN.md, the /brain surface and what
  friends can see. Nothing is deleted: everything it changed is recorded
  with its prior state, and Undo (in the toast, on the card, or in
  Memories → Retired) puts all of it back.
- Retirements travel to your other nodes; each node applies one itself.
  Memories that arrive later from a retired source, a retired memory
  that reaches a node late, a fuller revision of a retired photos day,
  and briefs seeded by a retired memory all land retired.
- Summaries now record exactly what they read (digests, weekly reviews,
  chapter headings), so later retirements find them exactly. Ticked
  summaries are rewritten without the retired memory at the next idle
  cycle on the node that does the thinking, at the same place on the
  timeline.
- Tend says why a confirmed belief is back ("back to check after you
  retired …").

### Changed — replaced and retired memories stay out of every reader
- Older versions that a fuller one replaced (photos days, visits,
  contact cards) no longer count in dossier totals, chapter and review
  inputs, cascades, goal and opportunity scans, galaxy pairings, stats
  or the timeline. A test now fails the build when a new query that
  reads the record ignores replaced or retired memories.
- Memories → Episodes hides retired and replaced rows by default; tick
  "retired & replaced" to see them, labelled.
- Ask's raw-SQL handle no longer sees retired or replaced memories even
  with the vault open.
- The Memories filter row wraps on a phone, and wide tables scroll
  inside themselves instead of widening the page.

## 0.5.68 — 2026-10-17

Schema **v58** (additive: `agent_directory` v56, relay stamps `synced_at`
on the timestamp-synced tables v57, `nodes` v58). Peers on 0.5.67 stay
wire-compatible; until both nodes run 0.5.68, nothing new crosses.

### Added — all your machines on one page, and who does the thinking
- ☰ → Peering lists every machine running Hearthloom for you (name,
  cloud or computer, version, how many agents, when it was last seen),
  synced through the always-on node.
- Each machine has a thinking setting — "does the thinking" (unchanged
  default), "leaves the thinking to others", or "takes turns": among the
  machines set to take turns, one live one runs the paid idle passes, and
  another takes over if it goes quiet for 20 minutes. The page warns when
  several machines all pay for the same thinking.
- A task waiting for an agent on a machine that's offline says so.

### Changed — your edits reach every node through the always-on one
- A node that syncs with the always-on node now also receives what your
  OTHER machines sent it: their task and note edits (the change journal
  no longer drops everything another node sent), and the always-on
  node's tasks, notes and goals (pulled back after each push and merged
  — newest edit wins). With a laptop and a Mac mini both paired to the
  cloud node, each sees the other's work.

### Changed — sync can now relay through a hub (schema v57)
- Data synced between nodes by timestamp (the usage ledger,
  notifications, extraction results, logs, sharing settings, plugin data,
  privacy relabels, contacts, locations, agent tasks and approvals) now
  pages by when THIS node last wrote or received each row. Before, a row
  passed on by a middle node kept its original time and a third node
  that had already synced past that time never got it. Groundwork for
  more than two nodes; nothing changes with two.

### Added — agents can move between your machines (schema v56)
- Each machine has a name (☰ → Agents → rename). Agents on your other
  machines are listed there too, and Ask can hand work to them; the task
  card says where the agent runs.
- **Move an agent** to your paired machine, or bring one here: its
  settings and saved tokens travel sealed so only the receiving machine
  can open them, it gets its own read-only key there (same life areas),
  tasks waiting for it go with it, and the old machine forgets it. Start
  on your laptop; move to an always-on machine later.

## 0.5.67 — 2026-10-17

Schema **v55** (additive: `agents`, `governance`, `agent_tasks`,
`agent_approvals`, `ask_log.tainted`).

### Added — Ask can now act for you, through agents you set up
- **Ask tells "find out" from "do it".** Ask a question and it answers;
  ask for something to be done ("email Ada the summary", "tidy my
  downloads folder") and it gathers what's needed and hands a
  self-contained task to one of your agents. The task appears under the
  answer as a card: waiting for your OK → running → done, with Approve,
  Don't and Stop.
- **☰ → Agents** (seeing or changing anything needs the vault unlocked;
  approving what's waiting does not). Add an agent: **Claude Code** on
  this Mac (full control — every action it wants comes back to Hearthloom
  for a decision), **Hermes** (partial — the task, plus the commands Hermes
  flags as dangerous, through an approval-hook script the page generates),
  or **OpenClaw** (sends only — after that OpenClaw's own settings apply).
  Each gets its own read-only Hearthloom key limited to the life areas you
  pick, and its token is sealed.
- **Rules.** For each kind of action — look things up, add to Hearthloom,
  send messages, calendar, spend money, change files, use websites,
  friends' Hearthlooms, anything else — "do it", "ask me first" or
  "never", for all agents and per agent. Everything starts on "ask me
  first"; presets Cautious / Assistant / Delegate. **After a task has
  read things you didn't write** (email, web pages, imports), sending,
  buying, file changes and websites always ask — overridable, with a
  warning. Limits on tasks per day and actions per task.
- No agent set up? The card says what kind of agent would fit, which
  preset, and how to add it.
- Everything is recorded: each dispatch and each governed action is an
  approval row; the outcome lands in your record as an `agent_task`
  memory; the bell announces approvals and finished tasks. Policy, tasks
  and approvals sync between your nodes (agent setups stay on their own
  machine).

### Security — Ask's guard on friends' Hearthlooms, tightened
- What a conversation has read now carries across its turns; raw queries
  and note reads count as reading content you may not have written; the
  check refuses rather than allows when it can't tell; and the newest
  memory titles and the daily digest no longer sit in Ask's instructions
  (a stranger's email subject could steer Ask from there).

### Fixed
- Hearthloom's MCP server answered every client with its newest protocol
  version; clients that don't know it (Claude Code 2.1) dropped the
  server. It now answers with the version the client asks for.

## 0.5.66 — 2026-10-08

No schema change (v54).

### Security — a sender could hide a real email or calendar event
- A record whose id ends in `#r2`, `#r3`… marks earlier versions of the
  same id as replaced — how photo days, visits and contact cards are
  updated. That rule ran for every source, and a mail's id is its
  Message-ID and an event's is its UID, both chosen by the sender. So a
  mail with `Message-ID: <known-id#r2>` hid the real message `known-id`
  from search, recall and Ask (it stayed in Memories). The rule now
  applies only to the three sources whose ids Hearthloom mints itself.
  Checked on the laptop record: no mail or calendar item was ever hidden
  this way (the only replaced items are photo days, one contact, one
  visit; private items were not visible to the check).

### Fixed — the top bar spilled past the window on medium-width screens
- Between roughly 680px and 1300px wide the navigation bar was wider
  than the window on every page (the page scrolled sideways and the
  right-hand buttons fell off). The bar now tightens its spacing first,
  becomes the ☰ drawer below 1140px (it used to wait until 680px), and on
  the smallest phones the mark stands in for the name. Measured with no
  overflow at every width from 320px to 1600px.

## 0.5.65 — 2026-10-07

No schema change (v54).

### Security — only the owner can unlock the vault
- Unlocking the vault, and trading a key for a signed-in session (which
  can do everything, the vault included), now need the owner: a signed-in
  session, an admin key, or a paired device's key (the phone — its key
  holds `read` + `ingest` + `notify`). Any other key is refused with 403:
  `read` alone, `read`+`write`, `ingest`, `notify`, `peer`, `mcp`, plugin
  and scoped keys. Before this, any ordinary key could unlock the vault.
- Locking stays open to any authenticated caller. The unlock event now
  records which key or session did it, as the server saw it.
- Unchanged: those other keys still reach routes that don't check a
  scope — a `read` key can still write to the non-private record.

### Added — Ask recipes: questions worth asking again
- ☆ on any question in the Ask panel saves it as a recipe; an empty
  panel lists your recipes as chips, and a click runs one. A recipe is an
  ordinary note tagged `#ask-recipe` (title = the chip's name, body = the
  question), so you rename, edit or delete it in Notes. A question asked
  with the vault open is saved as a private note.

### Added — a notification when something was written for you
- When the weekly review is written, the bell says so and links to it.
  When the month that just ended gets its chapter heading, the bell
  shows the heading and links to the biography. The backfill of older
  months stays quiet. One notice each, even with two nodes.

## 0.5.64 — 2026-10-07

Schema **v54** (additive: `friend_groups`, `peer_groups`). Peers on
0.5.63 stay wire-compatible (they ignore the `groups` field).

### Added — groups: share with several connections at once (schema v54)
- **A group is a named set of your connections** (☰ → Network →
  groups). You create it, you choose who is in it, and only your record
  edits it. A group can be given its own sharing (kinds of things, life
  areas, detail) and items can be pinned to it — tasks and notes offer
  "<name> (group)" in their share pickers.
- **What a group grants is added, never multiplied.** Each member gets
  their own sharing plus what each of their groups grants, checked one
  grant at a time: tasks granted by a group in "family" and memories
  granted directly in "work" never add up to "tasks in work". A group
  inherits nothing from the default template, so an empty group grants
  nothing and joining one never undoes a per-person "off". A revoked
  connection gets nothing through a group. Private stays unshareable.
- **Members are told.** A member's Hearthloom learns the group's name
  and who is in it (as you name your connections) and lists it under
  "groups you're in". In this version only the owner shares into a
  group.
- Deleting a group un-shares what was pinned to it; what you share with
  each person directly is untouched.
- Groups sync between your own nodes with the rest of the sharing
  settings. `GET/POST /v1/groups` (owner), `GET /v1/network/groups`
  (friend surface, `groups-v1`); the friend `offer` gains a per-grant
  `grants` breakdown.

### Fixed — "stop sharing" and "disconnect" on the Network page did nothing
- Both confirmation dialogs showed program text on the confirm button
  and, when confirmed, did nothing — a connection could not be revoked
  or removed from the page (the API always worked). Fixed; the dialogs
  now say "stop sharing" / "disconnect" and act.

## 0.5.63 — 2026-10-07

Security release. No schema change (still v53).

### Security — a connected friend's key reached the whole owner API
- **What was wrong.** The key a friend's node uses to read what you
  share was only checked on the friend-facing routes. Every other route
  accepted it as an ordinary key: on a login-protected node it could
  read tasks, notes and search, list keys, write tasks, and unlock the
  vault. The sharing settings limited the friend routes only. Found
  2026-10-07 while building groups; confirmed on a throwaway node. The
  hole dates from the first friend keys (v30/v46) — every release up to
  and including 0.5.62 has it.
- **The fix.** A key whose only scope is `friend` now reaches a fixed
  list of friend-surface routes (`friend_route_allowed` in http.rs —
  default-deny) and is refused everywhere else with 403. Nothing a
  friend's node legitimately calls changed.
- **Not changed, and worth knowing.** Other ordinary keys (`read`,
  `ingest`, `notify`…) are still accepted on routes that don't check a
  scope — the long-standing "trusted integration" posture. A `read` key
  can write. Scoped keys (the ones with grants) and plugin keys were
  already confined.

## 0.5.62 — 2026-10-07

Schema **v53** (additive: `llm_usage.items`). Peers on 0.5.61 stay
wire-compatible.

### Added — monthly budget, and embeddings on the Spend page (schema v53)
- **Monthly budget.** The Spend page has a budget tile: set a dollar
  figure for the calendar month (UTC) and you get one notification at
  80% and one at 100%, with a meter on the tile. It is an alert, not a
  cap — nothing is switched off. Spend is counted across both nodes from
  the price table; models with no price on file add nothing. The alert
  names the threshold and the budget, never the amount spent (that stays
  behind the vault). `POST /v1/llm/budget {"monthly_usd": 50}`; null or
  0 clears it.
- The budget follows the laptop to the always-on node with the
  operational mirror. A budget set on the always-on node does NOT travel
  back to the laptop (the mirror is one-way, like the profile card); its
  alerts still reach both nodes.
- **Embedding runs are ledger rows.** Each embedding backfill that did
  work records one row (`local:all-MiniLM-L6-v2`, purpose
  `embed_backfill`, `items` = chunks embedded, no tokens), priced at $0 —
  "free", not "no price on file". New column `llm_usage.items`; it rides
  the existing usage sync leg as an additive field.

### Added — Ask answers appear as they are written
- The final answer now streams into the Ask panel instead of arriving
  all at once (first words after ~5–8s on a two-round question that
  used to show nothing for ~13s). Tool rounds are unchanged. The text
  shown while streaming is a preview: when the answer is complete it is
  replaced by the checked version (citations verified, chips resolved),
  and a reply that is cut off or has to be redone is taken back off the
  screen.
- Streamed for Anthropic, OpenAI and Grok. Gemini and custom endpoints
  still answer in one piece (a custom server may not report token usage
  on a stream, and the Spend ledger must not read zero). The OpenAI/Grok
  path is covered by tests only — it has not been run against a live key.
- `hearthloom query`, `POST /v1/query` and the Ask eval are not streamed
  and behave as before.

### Added — life-area limits for scoped keys
- **A scoped key can be limited to life areas** (work, personal, family,
  health). Its reads — search, recall, timeline, dossiers, traverse,
  tasks, notes, and the MCP read tools — then return only those areas;
  an entity from another area reads as unknown. The API Keys page has
  the checkboxes; no schema change (`grants.areas`).
- An area-limited key cannot hold the Ask grant (refused at mint and at
  request, denied at the route table): Ask's tools read through raw SQL
  and a thread pool the area filter does not cover.

### Added — About me: make private, remove
- Every belief has **make private** (moves it into the vault: hidden
  while locked, never in an agent's briefing) and, once answered,
  **remove** (it was never right — off the page for good, with a second
  click to confirm). A removed belief is kept as `rejected` so it is
  never proposed again. "No longer true" is unchanged.

### Fixed — Ask spent a repair round on chart questions
- The "neither tool nor answer" reply now has a name: the model sends a
  bare chart spec (keys `type`, `data`, `series`, `title`, `xKey`) with
  no answer around it — four times in the laptop log, each recovered by
  the retry. The repair message now says where a chart belongs, and an
  answer object followed by a stray chart fence is read as the answer
  instead of failing to parse.

### Fixed — reads a scoped key should never have reached
- `GET /v1/tasks/deleted`, `/v1/notes/origins` and `/v1/notes/vaulted`
  are now denied to every scoped key. They sat under the tasks/notes
  grants but are not filtered by scope: purged-task text ignored the
  vault, and the origins list included a per-origin private count.

## 0.5.61 — 2026-10-07

Scoped API keys with MCP writes, the About-me page, the capture endpoint
for the phone, and model choice in the provider panel. Schema **v52**
(additive: one column, one table).

### Added — scoped API keys (v52)
- **A key can be scoped by grants** instead of coarse scopes: none /
  read / write per class (tasks, notes, memory), plus `ask` and a
  write-only `capture`. A scoped key reaches ONLY its default-deny route
  table (`KeyGrants::permits`); everything else is 403. Ordinary keys
  are unchanged.
- **It never reads while the vault is open** (403 until it relocks);
  writes still land.
- **Expiry presets** when minting (1 hour to 90 days, or never), with a
  countdown in the list. **Caps**: writes per hour, questions per day
  (in memory; reset by a restart).
- **Ask, then approve**: `POST /v1/keys/request` lets an agent ask for
  grants; it appears under ☰ → API Keys (and as a notification), lapses
  after 10 minutes, and on approval the requester collects the secret
  exactly once.
- **Writes over MCP without a fifth tool**: `propose_memory` takes
  `kind` (memory | task | note) and `mode` (propose | commit). Commit
  adds a task or note directly where the key holds write on that class;
  memories can only be proposed. MCP's read tools honour the same grants
  and the vault rule.
- **Activity and Undo**: every write by a scoped key is recorded under
  `agent:key:<name>` (fixed server-side — the key cannot name its own
  actor). ☰ → API Keys → activity lists what it created, with Undo
  (archives the task or note; still restorable).
- Not built: limiting a key to parts of your life (work / personal /
  health). That needs a per-request filter in every read query.

### Added — About me (☰ → About me)
- One page for everything Hearthloom holds as true about you: the
  identities it treats as you, confirmed beliefs by kind with origin
  ("you said" / "Hearthloom inferred") and their evidence, beliefs
  waiting for your answer, people and roles, goals, what used to be
  true, and the exact briefing an agent session loads.
- Correct a belief (your wording replaces it; the old one moves to
  "used to be true"), mark one no longer true, answer a pending one, or
  add your own. `GET /v1/portrait`; no model call; private items are
  absent while the vault is locked.

### Added — one-tap capture (server side only)
- `POST /v1/ingest/capture`: files a captured thought as a task (if it
  reads like one, or carries a task hashtag) or a dated note. Write-only
  — it returns the new id and nothing else. Accepts the device `ingest`
  scope or a `capture`-only scoped key; dedupes on `client_ref`. The
  iPhone side is specified in the [hearthloom-ios](https://github.com/metavert-io/hearthloom-ios) repo's `CAPTURE-TASK.md` and not
  built.

### Changed
- AI provider panel: each tier's model field offers that provider's
  models (Opus 5.5, Sonnet 5.5 and Fable 5.1 among them), and a tier on
  an always-thinking model gets an effort selector. Defaults are
  unchanged (Opus 4.8 / Sonnet 4.6 / Haiku 4.5).

## 0.5.60 — 2026-10-07

The Ask engine reworked against the 2026 RLM literature, a Spend page,
conversation-level Ask history and privacy, a custom/per-tier provider
layer, and three freeze/hang fixes. Reasoning and what was deliberately
NOT adopted: the design log 2026-10-05
§1.3/§1.6; the system map: `architecture.md`.

Measured with `hearthloom eval --ask` (26 questions, Opus 4.8 high tier):
cost per question $0.31 → $0.11, rounds 3.6 → 2.6, 79% of input tokens
cached, latency unchanged at ~29s — 80% of which is the model writing
its answer.

### Fixed — a dead mount could hang a question forever, and the daemon with it
- **Every Ask tool runs off the async runtime with a 40s limit.** A tool
  that touched a wedged network mount (a stale HearthFS/NFS mount after
  a reboot) blocked a runtime worker for good and the question never
  returned; a timeout is now reported to the model as a failed tool.
- **Mount liveness is probed in a child process** with a 2s deadline,
  and a dead mount is remembered for 30s. A thread blocked on a dead
  mount cannot be cancelled and — found live — keeps the whole daemon
  from EXITING: it hung in exit holding its port until a reboot.
- Ask's source inventory (a full episodes scan before the first model
  call of every question) is kept for ten minutes.

### Added — effort levels and laptop-only model trials
- On always-thinking models (Opus 5.x, Sonnet 5.x, Fable) the provider
  sends `output_config.effort` = the tier's own name, adds reasoning
  headroom to `max_tokens`, and leaves every earlier model's request
  byte-identical. `llm.effort.<tier>` overrides the level.
- A per-tier route may name the SAME provider with a different model —
  a node-local model override that does not sync to the peer.
- Trial result, same 26 questions: Opus 5.5 at HIGH effort passed the
  same checks at $0.20/question and 54s (vs $0.11 and 29s on Opus 4.8) —
  3.5× the output tokens, all reasoning. Not adopted; medium effort is
  untested. Defaults stay on 4.8.
- The eval prints where the time went: model vs Hearthloom's tools vs
  other, output tokens/second, and the slowest tools by name.

### Added — Ask: fewer rounds, one fan-out, checked citations
- **Batched tool calls.** The model may return `{"calls": [...]}` with
  up to 4 independent lookups in one round; each saved round is a full
  LLM round trip.
- **Seeded first round.** The hybrid search on the question as asked
  runs before round 1 (local, no LLM) and is handed to the model, so a
  simple lookup can answer in a single call.
- **`map {sql, instruction}`** — the one depth-1 primitive. Reads up to
  40 rows and has the Low tier apply the instruction to each, 8 at a
  time, one line back per row; for questions where every row has to be
  read. ≤2 per ask; private scope is excluded even with the vault open
  (`Store::read_query_public`); sub-calls land in the usage ledger as
  `ask_map` under the ask's id.
- **Citation check.** A cited id that never appeared in the evidence
  gathered is removed, recorded in the trace (`citation_check`), and the
  answer says so. `POST /v1/query` returns `dropped_citations`.
- **`hearthloom eval --ask`** (`eval/ask-eval.yaml`) — opt-in, spends
  real tokens: runs each question through the full engine and reports
  pass/fail plus rounds, tokens, cached share, dollars and seconds. The
  baseline for judging a model swap or prompt change. Seed set of 26
  runnable questions and 6 skipped templates that need the owner's
  ground truth (the retraction cases). `--only id1,id2` reruns a subset;
  the run stops on a billing/credentials refusal instead of failing every
  remaining question; a content miss prints the answer.
- The Ask loop accepts near-miss call shapes (a bare list of calls, a
  lone call object under `calls`, `name` for `tool`) and asks the model
  to retry a reply that is neither a call nor an answer, where it used
  to fail the whole question.

### Added — `custom` LLM endpoint and per-tier routing
- **`custom` provider**: any OpenAI-compatible endpoint (Ollama, LM
  Studio, vLLM, OpenRouter) by base URL, key optional. Integrations →
  AI provider shows the address field only while something uses it.
- **Send one tier to a different provider** (e.g. Low → a local model)
  via `llm.route.<tier>.provider` / `.model`; the ledger records the
  provider that actually served each call.
- Both are **node-local**: the address and routes never sync to the
  peer, and a `custom` active provider sends no LLM envelope at all.

### Changed
- **Prompt caching on Anthropic calls.** The system prompt goes out as
  one cached block, and Ask's is now byte-stable (today's date moved
  into the conversation) — rounds after the first read ~10k tokens of
  schema + BRAIN.md at the cache-read price. Watch `cache_read_tokens`
  in the ledger; anything volatile added to that prompt zeroes it.
- **Ask round token cap 3000 → 12000** (a cap, not a spend; reasoning
  counts against it on always-thinking models).
- **Price table**: Opus 5.5 ($4/$20, cache read $0.20), Sonnet 5.x
  ($2/$10) and Fable 5.1 (cache read $0.25) are matched before their
  families. The import cost estimator now reads the same table (it had
  Opus input at $15).
- Tool results reach the Ask model inside `<tool_result>` fences
  declared as data, not instructions.

### Security
- **Outbound gate on friend handles** (`nsearch`, `nfetch`, `ntasks`,
  `nrels`, `nnotes`, `nnote`, `noffer`), enforced in code: they run only
  when the user's own question names that friend, and only before the
  ask has read imported content, a mount, a bulk `map` read, or another
  friend's brain. Closes the path where text in a mail or clip could
  steer Ask into sending private content out as a "query".

### Fixed
- A reply cut off at the token cap, or refused by the provider, is now
  named as such (`Completion.stop`) instead of surfacing as "no JSON in
  response".
- Switching provider with a tier left blank kept the previous provider's
  model id; it now falls back to the new provider's default.

### Added — Spend page (☰ → Spend)
- **What the thinking costs**: every AI model call priced and broken
  down. Headline tiles (today, this month, projected month, mean cost per
  question, cache savings, window total); spend per day as stacked bars
  switchable by model / purpose / provider / tier, with a hover readout;
  a model × purpose grid; a tier split; the cost distribution of
  questions and the ten dearest, each linking to its trace; and the full
  report table — sortable, with CSV export. Period presets, custom
  dates and a node filter.
- `GET /v1/llm/spend?from=&to=&node=` returns day × provider × model ×
  tier × purpose cells (priced, with cache savings), month-to-date and
  per-question figures. Vault-gated like `/v1/llm/usage`.
- A series keeps its color when the window or filter changes; past seven
  series the rest fold into "other". Unpriced models show tokens and "no
  price on file".
- Not built (proposed, deferred): recording non-LLM models (local
  embeddings) in the ledger, and a monthly budget alert.

### Changed — Ask history is conversations, and private ones are sealed whole
- **One history entry per conversation.** A follow-up no longer appears
  as its own item: the entry is the opening question with an "N
  questions" count, ordered by latest activity; opening it replays every
  turn and a new question continues it. Search matches any turn. Delete
  removes the whole conversation (`DELETE /v1/ask/{id}`).
- **A conversation is private as a whole.** One question asked with the
  vault open seals every turn of that conversation — earlier ones
  included. While locked it is absent from the history, unreachable by
  id, thread, delete or Ask's own `ask_log` SQL, with no count of what is
  hidden. Conversations recorded before this rule are sealed the same
  way.
- **Seal a conversation by hand.** A 🔒 button in the Ask header (for the
  open conversation) and on each history item makes it private without
  asking anything — for something you find sensitive that the vault
  logic didn't catch. Sealed while locked, it leaves the screen at once.
  A hand-sealed conversation can be made public again with the vault
  open; one that contains a question asked with the vault open cannot,
  ever. Private conversations carry a 🔒 mark in the history.
  `GET/POST /v1/ask/{id}/privacy`.
- **The panel follows the lock.** Locking or unlocking (the top-bar
  button, the Privacy card, or the timed relock) refreshes the history at
  once and clears a conversation from the screen if the lock now seals
  it.

### Fixed — Ask panel and plugin pages
- The Ask panel's top row ("New question", the title, debug, ×) sat
  under the menu bar; the panel now starts below the bar's measured
  height.
- Plugin pages (e.g. Presence map) show a spinner until the page is
  alive, wait and retry while Hearthloom isn't answering, and offer "try
  again" instead of leaving the browser's error page in the frame. Also
  fixed: a page that loaded before its token arrived never got it.
- Price lookups re-read the config (and the keychain) once per ROW;
  they now reuse it for a minute. The usage views were paying this too.

### Fixed — dashboard freeze on a cold start (2026-10-06)
- **`/v1/stats` could wedge the whole node** ("clearing the desk…" on
  every screen). It ran five full walks of the episodes table plus a
  ~40k-lookup entity ranking under the store lock, with no single-flight:
  on a cold page cache one compute took 26s and every poll started
  another. Now: the composition is ONE scan (`Store::episode_composition`),
  the locked episode count is index-only, the entity ranking resolves
  merges in memory and is kept for 10 minutes, at most one compute runs,
  and once a value exists every caller is served it immediately while an
  expired one refreshes in the background. Refreshes went from 3–26s to
  under half a second; a compute over 500ms logs its per-query timings.

### Not changed, on purpose
- Default model ids stay `claude-opus-4-8` / `claude-sonnet-4-6` /
  `claude-haiku-4-5`. Run `hearthloom eval --ask` before and after any
  swap to the 5.5 models.
- No recursion beyond depth 1, no Clef/Jev router, no fine-tuned Qwen
  for Ask — see the design log for why, and for the deferred router trial
  and the scoped local-extractor plan.

## 0.5.59 — 2026-08-17

### Added — optional Sentry APM (doubly gated; fleet-wide observability)
- **The daemon can report crashes/errors/performance to Sentry — behind
  TWO independent gates.** Gate 1, operator config: the SDK activates
  only when `SENTRY_DSN` is present at boot (sealed env on a personal
  node — new `hearthloom secret set|list` CLI writes it, value from
  stdin; machine env on a hosted node). No DSN ships in this repo;
  absent config is a quiet no-op. Gate 2, user consent: the Settings →
  diagnostics "Share error reports" toggle (consolidation_state
  `telemetry.error_reporting`) gates every event client-side via
  before_send + the traces sampler, applying instantly with no restart.
  `SENTRY_DEFAULT_OPTIN=1` lets a hosted distribution default consent
  ON (disclosed in the card; an explicit user choice always wins) —
  a hosting provisioner injects exactly that at machine create.
- **Privacy stricter than Sentry's own quickstart**: send_default_pii
  hard-off (request headers carry PATs/session cookies), no request
  bodies, no episode content — panics, `tracing::error!` lines, and
  route-templated HTTP transaction timings only. `/health` never
  traced. Environment auto-tags tenant/local; release
  `hearthloom-daemon@<version>`.
- **End-to-end distributed tracing**: the HTTP layer continues incoming
  `sentry-trace`/`baggage` headers — the iOS app's ingest POSTs and the
  hosting provisioner's control calls stitch into one cross-project
  trace. Default server trace rate 0.1 (`SENTRY_TRACES_SAMPLE_RATE`).
- **Surfaces**: `GET/POST /v1/settings/telemetry` (status + consent),
  `POST /v1/settings/telemetry/test` (sends one test event, reports
  whether the transport drained — honest about which gate blocked it
  otherwise), and the Settings diagnostics card (renders only on
  DSN-configured builds).

## 0.5.58 — 2026-08-17

Carries BOTH post-0.5.57 waves: v50 (llm_usage, committed 2026-08-16 but
never released) and v51 (the iOS device-feed wave).

### Added — v51: the iOS device-feed wave
- **Unified location model + cross-source dedup (Part A, the
  centerpiece)**: new `location_observation` table receives every
  geolocated signal from every source (photo geotags backfilled and
  dual-written, CLVisit dwells, calendar venues, scan captures) keyed
  UNIQUE(source, source_ref); the new `visits_finalize` consolidation
  pass clusters each closed day spatially (~100 m, grown by accuracy)
  and temporally (≤20 min gap) into canonical `visit` episodes citing
  every contributing source — photo + GPS + calendar at one place/time
  become ONE visit, never three episodes. A lone geotagged photo is not
  a visit (dwell or ≥3 observations over ≥20 min required). Minting
  rides the photo_day supersession precedent (`visit_day` ledger,
  superset guard, `visit:<day>:<idx>#r<n>` refs, shrink-absorption);
  visit episodes feed the Atlas.
- **Eight new ingest endpoints** (`POST /v1/ingest/…`, ingest-scope
  PAT, idempotent re-POST = pure duplicates): `contacts` (durable
  contact_card store → Person entities attribute-first, the identity
  backbone; changed cards re-mint under #r<n>), `calendar` (rides
  source="ics" so live phone events dedupe against .ics imports on
  event UID; venues with coordinates feed the location layer),
  `reminders` (upsert into tasks under deterministic tk_rem_<hash> ids,
  journaled, completion one-way), `location` (CLVisit dwells — the
  flagship), `motion` (`trip` episodes), `media` (`media_play` episodes
  + Track/Artist/Show entities), `scan` (receipt/business_card/document
  episodes from OCR text; `ios-scan` joins the extraction allowlist so
  the LLM pass mines merchants → Org and card people → Person;
  best-effort receipt total parsed), `focus` (attention states).
- **`device_state` is a source-generic attention stream** (harmonized
  with the hpresence ember's model): iOS Focus modes feed it first; a
  future hpresence release can post coalesced app/idle spans into the
  same stream. Re-POSTing an open span's key with an end time closes it
  in place.
- **Three new peer legs** under the peer-sync-default law:
  `/v1/sync/locations` + `/v1/sync/device_state` (telemetry pattern)
  and `/v1/sync/contacts` (LWW by updated_at); `visit_day` is
  deliberately node-local — each node re-clusters synced observations
  and converges.
- **Privacy**: `ingest.device.scope=private` consolidation-state toggle
  forces everything location/motion/focus mint to scope private;
  contacts/calendar/media/scan default personal.
- **Ingest audit polish (Part C)**: `/v1/ingest/status` reports all ten
  device sources (count / last_ingest_at / days_covered); every
  accepted batch logs a human-readable ref (day span, card count,
  state) into `ingest_log` for the iOS Sync-history screen.
- **Ask can introspect its own utilization**: new RLM tool
  `llm_usage {days?, ask_id?}` over the v50 ledger — priced aggregates
  or one ask's per-call trace — prompt-restricted to explicit
  usage/cost questions; the blanket vault gate applies unchanged.

### Added — v50: llm_usage token/cost accounting + Ask observability
- **Every LLM call lands one ledger row** (v50 `llm_usage`): daemon
  `llm::call` is now the ONE way to reach the provider (all 16 sites:
  14 consolidation passes + 2 Ask) — purpose/ref/model/tier,
  input/output/cache tokens, latency, status, on success AND error.
  Tokens are stored truth; dollar cost computes at read from
  `provider::pricing_for` + `llm_pricing` config overrides (unknown
  model = "no price on file", never fabricated).
- **Monitoring → "LLM usage"**: 7/30/90-day × both/local/cloud,
  cost-per-day chart, by-purpose and by-model tables.
- **⌗ debug on every Ask history row** → full trace modal: per-round
  model/latency/tokens, full tool results (capped 24KB), repair and
  finish steps, ledger rows with priced totals
  (`GET /v1/ask/{id}/trace`).
- **Blanket vault gate** on both read surfaces (403 while locked,
  enforced at the store and the raw-SQL shadow view too) — traces can
  quote vaulted content and spend patterns reveal vaulted activity.
  Peer-synced via `/v1/sync/llm_usage` (telemetry pattern).

## 0.5.57 — 2026-08-16

### Performance
- **semantic_pairs pass 27s→2s per cycle** (measured live: candidate
  query 31.0s→2.7s, pass 26940ms→1975ms, same 80 pairs): the candidate
  feed ranked all ~252k episodes with a correlated
  `COUNT(*) FROM episode_entities` per row — 252k index re-scans under
  the store lock every cycle. It now aggregates episode_entities once
  and joins episodes by primary key. Zero-entity episodes drop out of
  the feed by construction (they were accidental filler in sparse
  sources — the feed's stated intent is "entity-rich").
- **opportunity_scan deliberately unchanged** after evaluation for the
  v49 ANN index: it is watermark-incremental (~114ms/cycle, cost scales
  with new chunks); a global KNN cannot restrict to just-ingested
  episodes and would silently miss matches. Rationale documented in the
  code and the design log.

## 0.5.56 — 2026-08-13

### Added
- **sqlite-vec ANN search** (v49): `vec_chunks` vec0 index (float[384],
  cosine, rowid = chunks.rowid) behind `vector_search`. New embeddings
  dual-write; the consolidation cycle backfills history (≤500/batch,
  breaths between); once the index covers every embedded chunk the
  hybrid-search vector leg switches from the brute-force
  load-every-embedding scan to KNN (oversampled 8×, best-chunk-per-
  episode, identical scope/vault semantics — plus both paths now
  exclude superseded episodes, matching the FTS leg). Brute-force stays
  as the fallback until coverage, and forever for off-dimension
  vectors. The index is derived and rebuildable: excluded from the
  readable export, rebuilt from `chunks.embedding` on any node. RRF
  fusion weights untouched.
- **iOS ingestion verification surface** (v48): `ingest_log` audit
  trail + `GET /v1/ingest/status` (per-source sample counts, last
  ingest, days covered) and `GET /v1/ingest/recent` (paged accepted
  batches) — raw device batches finally have a read path before the
  daily finalize mints episodes. Keyless loopback or `read`-PAT.
- **Guarded SQL endpoint** `POST /v1/sql` (keyless loopback / session,
  or admin PAT) over the RLM's read_query surface; eval harness gains
  the `sql` tool (both yaml cases now runnable) and a SKIP verdict for
  offline virtual sources (vsearch-hearthfs no longer poisons the tally).
- **Semantic-search card** (Integrations + wizard): consented one-time
  ~90MB all-MiniLM download from Hugging Face — staged, progress-polled,
  disk-space-checked, validated by a real tract load + smoke embed
  before atomically installing and self-restarting. Failure leaves the
  node FTS-only, exactly as before.
- **Git repo auto-discovery** `GET /v1/ingest/discover-git` (bounded
  home walk, ≤3000-commit + authored-by-this-machine recommendation) +
  wizard "scan for my repos" confirm-then-ingest list.
- **First-value moment**: the wizard now renders your own last week
  inline after the first successful ingest (recall, not a promise).
- **Desk "recently deleted" drawer** over `/v1/tasks/deleted` +
  journal restore; **note version browser** ("history" mode in the
  editor) over new `GET /v1/notes/{id}/versions[/{entry}]` — op_journal
  post-images, vault-gated by the note's current visibility; loading an
  old version into the editor is the human save gesture.

### Fixed
- `hearthloom bench` now uses the CLI's stored keychain key (it only
  read `HEARTHLOOM_API_KEY` and 401'd on auth-locked nodes).
- A dead FUSE mount (mountpoint present but empty) now reads as
  **offline** for magic-path virtual sources — `@search` is the
  liveness probe — instead of 500ing mid-read; the eval SKIPs it.
- Journal restore of a task whose tombstone carried `status=deleted`
  now restores to `open` (an invisible restore isn't a restore).
- Playwright verify script (`scripts/wizard-verify.mjs`) extended to
  the 0.5.56 surfaces: embeddings card, git repo scan, deleted-tasks
  drawer + restore-to-archive, note history mode.

## 0.5.55 — 2026-08-13

### Added
- **The onboarding wizard grows up** (#/welcome — the 2026-07-12 design
  completed): a new **"protect this brain"** first step renders on any
  auth-OPEN node that isn't provisioner-managed and creates the admin
  login from the browser (`POST /v1/auth/bootstrap` — the UI
  counterpart of scripts/bootstrap.sh: the admin exists → the door
  locks, and the creator is signed straight in so the wizard just
  continues). Skippable, with an honest "the record stays open" note.
- **The Integrations cards ARE the wizard steps**: integrations.js now
  exports `paintAnthropic` / `paintGmail` / `paintPair` (+
  `initHelpers`), and #/welcome mounts them directly — the wizard's
  hand-rolled AI-key form is gone (replaced by the full multi-provider
  card with per-tier models), and two new optional steps appear: **keep
  mail current** (the Gmail live-pull card) and **bring your phone**
  (the pair-a-device QR card — first-run pairing becomes a scan). Step
  numbers are computed, so conditional steps never leave gaps.

### Fixed
- **First-boot Desk race**: the empty-brain redirect to #/welcome could
  replace the view while desk.js's async mount was mid-flight, throwing
  `Cannot set properties of null` on the quick-add wiring. The mount now
  bails cleanly when its hosts are gone.

## 0.5.54 — 2026-08-13

### Added
- **Pair a device (QR)** — Integrations → companions: one click mints a
  `read,ingest,notify` device PAT and renders it as a QR
  (`hearthloom://pair?url=…&pat=…`) the iOS app can scan — self-host
  pairing becomes a scan instead of a paste (server half of iOS ASK-4).
  QR encoder is the vendored MIT qrcode-generator 1.4.4 (no CDN).
- **Pulse "today so far"** — health series now end at the current
  moment, not the last export: `GET /v1/health/today` rolls up today's
  LIVE device-streamed samples (v44 `health_sample`, coarse-vault-gated
  like the vquery surface) and Pulse appends the intra-day point with
  each metric's own aggregate (steps sum, resting-HR min, sleep hours
  by wake-day, …).

## 0.5.53 — 2026-08-13

### Added
- **Google Mail integration card** (Integrations → companions) — connect
  the Gmail live pull from the dashboard: app-password instructions with
  a direct link (myaccount.google.com/apppasswords — Google hides the
  page from its menus), test-then-store (a real IMAP login must succeed
  before anything persists), pull-now/disconnect, last-pull status.
  `GET/POST /v1/integrations/gmail`; the credential is persisted via the
  sealed-secrets upsert (`set_env_vars`) — never a raw `.env` write,
  which would clobber the sealed file — and takes effect without a
  daemon restart.

## 0.5.52 — 2026-08-10

### Added
- **Gmail live federation (Tier 3)** — the `gmail_pull` automation pulls
  new mail over app-password IMAP each consolidation cycle into a rolling
  `archives/gmail-live.mbox`, registered as the `gmail-live` virtual
  source (searchable/fetchable/promotable like the Takeout archive). The
  archive's Core strata (Sent ∪ Category Personal ∪ Starred) materialize
  as episodes automatically, deduped against the Takeout by Message-ID
  (`source="mbox"` convergent identity). Gmail categories are annotated
  via a ranged X-GM-RAW search (X-GM-LABELS doesn't carry them). Silent
  no-op until `GMAIL_IMAP_USER`/`GMAIL_IMAP_PASSWORD` land in
  `~/.hearthloom/.env`; first run backfills `GMAIL_IMAP_BACKFILL_DAYS`
  (default 90), 2000 messages/cycle cap.
- **Incremental mbox sidecar indexing** — `mbox_index::append_index`
  indexes only newly appended bytes and refreshes the fingerprint in
  step, so live appends never trigger a Takeout-scale rebuild; sidecar
  `meta` (incl. the IMAP `uidvalidity:last_uid` cursor) survives full
  rebuilds.

## 0.5.51 — 2026-08-10

### Added
- **Tend "tidy the queue"** — re-applies the current precision rules to the
  EXISTING backlog (the rules previously only gated fresh scans):
  auto-resolves same-first-name pairs whose surnames conflict as distinct,
  never touching pairs that share an identifying attribute
  (`POST /v1/reviews/retriage`).
- **Manual merge from the person modal** — an "add identity…" field claims
  an email/handle onto that person, folding in any existing owner
  (reversible), so unifying someone's several addresses no longer needs
  the CLI or Tend.
- **Remove revoked grants** — a "remove" button on struck-through grant
  rows deletes them for good (`DELETE /v1/grants/{friend}`; refuses an
  active grant — revoke first; drops that friend's item shares too).

## 0.5.50 — 2026-07-29

### Changed
- **Tend uses email-derived full names as merge evidence** (Jon's
  insight): the record usually knows the full name behind an address, so
  a person whose name spells another person's email localpart — mreyes /
  morgan.reyes / morganreyes ↔ "Morgan Reyes" — queues at 0.99, the
  strongest signal short of an identical address. Same-first-name-only
  shapes (jsmith ↔ Morgan Reyes) never match; surnames under 4 chars are
  too ambiguous to anchor. This leg needs no embedding model, so it runs
  on nodes without one.

## 0.5.49 — 2026-07-29

### Added
- **Sharing activity notifications, both directions.** A friend ticking a
  checklist item notifies the owner instantly ("Sam checked off …");
  and each node watches what its connections share TO it (`friend_activity`
  automation + the Desk rail load), notifying on new shares, checklist
  progress, and completions — first sight baselines quietly, no replayed
  history.
- **Tend search** — a filter box over the WHOLE identity-review queue
  (names and identities, not just the dozen on screen).
- **Settings lists every claimed identity with a remove (×)** — mis-claims
  are undoable (`POST /v1/identity/unclaim`; the entity keeps existing,
  only the binding goes).

### Changed
- **Tend precision** (the same-first-name flood): conflicting surnames now
  count as affirmative evidence of distinctness (never queued); a bare
  single-token name ("Ben") queues at most ONE question — its best match
  at a higher (0.92) similarity bar — instead of one per acquaintance.
  Also: LinkedIn's `@reply.linkedin.com` / `@bounce.linkedin.com` relay
  addresses are machine addresses now (never Persons).
- **Avatar polish**: initials are first+last ("Morgan Reyes" → MR; your
  own card/email name → JR, never "ME"); the hamburger ☰ IS your avatar
  now (removed from the Settings row); avatars accept up to 1MB.
- **Task sharing UX**: the picker defaults to "(choose who)"; un-sharing
  updates the open card in place — badges and the panel redraw without a
  full repaint, so the card stays open where you were.
- Upgrade line reads "Running most recent" (no wrap).

### Fixed
- **Cloud node CPU/memory finally collected**: the monitor sampled via
  `ps`, which the tenant image doesn't ship — silent "not enough data"
  forever. Falls back to /proc/self (VmRSS + jiffies delta) on Linux.

## 0.5.48 — 2026-07-29

### Fixed
- **Task/note/relationship share pickers now offer everyone you share TO.**
  The pickers were populated from outbound friend connections only — but the
  common posture is a friend who connects INBOUND to your always-on node
  (a grant, no outbound entry), so the share controls never rendered. They
  now list active grants ∪ outbound connections; with grants peer-syncing
  (0.5.47), the picker works on every node.

## 0.5.47 — 2026-07-28

### Added
- **iOS photo-location ingest, reconciled with the Mac scan (schema v47).**
  `POST /v1/ingest/photos` (scope `ingest`) lands geotag points — never
  images — in the durable `photo_point` store, keyed on
  `<unix-capture-secs>|<filename>`: the identity BOTH the Mac
  Photos.sqlite scan (which now feeds the same store) and the phone can
  see, so the two sources UNION instead of duplicating. The
  `photos_day_finalize` pass mints `photos#YYYY-MM-DD` episodes from the
  union via the same adapter day-builder; a day that later GROWS (late
  phone photos) re-mints under **THE SUPERSESSION PATTERN** (documented
  in CLAUDE.md for reuse): a revisioned ref (`photos#DAY#r2`), receiver-
  side marking derived purely from the ref (zero wire changes, peers
  converge on identical episode ids), a superset guard so a points-poor
  node never clobbers a rich day, and `superseded_by` lifecycle metadata
  excluded from search/recall/timeline (Browse still shows history).
  Photo points replicate between peers (`/v1/sync/photos`) since the Mac
  scan lives on the laptop and the phone posts to the tenant.
- **Grants + shares sync between a user's own peers**
  (`/v1/sync/sharing`, LWW by the new `grants.updated_at`): the sharing
  posture — default template, per-friend matrix, revocations, item
  shares — is now ONE thing you can view and edit on any of your nodes;
  a change on the laptop reaches the tenant (where friends actually
  connect) within a sync cycle and vice versa. Friend keys stay on the
  node that minted them.

## 0.5.46 — 2026-07-28

### Fixed
- **Ask sharing introspection on a granting-only node.** The RLM's network
  section (and with it the `sharing` handle) only rendered when outbound
  friend connections existed — a node that GRANTS but doesn't connect out
  (a hosted node's posture) couldn't answer "what am I sharing with
  Sam?" from the actual sharing posture. The handle is now advertised
  whenever grants exist.

## 0.5.45 — 2026-07-28

### Added
- **Granular friend sharing (schema v46)** — the friend surface grows from
  episodes-only to a full consent matrix (design log 2026-07-28):
  - **Share matrix with live inheritance**: a DEFAULT sharing template
    (`grants` row `__default__`) every connection inherits, with per-friend
    tri-state overrides (on/off/inherit per content class — memories, tasks,
    notes, relationships, profile card — plus spheres, excerpts/full,
    completed-tasks and evidence-tier-people flags). Changing the default
    updates every inheriting connection instantly. Existing grants were
    frozen to their exact current behavior at migration.
  - **Explicit item shares** (`shared_items`): pin a specific task, note, or
    relationship to a named friend — readable even when its class is
    categorically off, full detail always, optional expiry, optional
    `collaborate` (checklist ticks — the ONE friend write, audited as
    `friend:<name>`, toggle-only). Un-share (and privacy relabels) take
    effect on their very next request; nothing is ever copied to their node.
  - **Operational reads over the friend surface**: `/v1/network/tasks`
    (open/backlog/done, done gated), `/v1/network/relationships` (declared
    rows; evidence-tier people when opted in), `/v1/network/notes` +
    `/v1/network/note/{id}`, `/v1/network/shared` (the explicit bundle),
    `/v1/network/offer` (the MAY descriptor), `/v1/network/profile` (my
    calling card, curated on the Network page). hello now advertises
    capability strings; older peers degrade cleanly.
  - **Relationship seeding on connect**: connecting a brain creates/claims a
    Person from their profile card (stable `brain:<name>` handle + their
    emails) and a declared `friend` relationship — existing connections are
    seeded retroactively on the next Network-page visit.
  - **Ask integration**: new RLM handles `ntasks`/`nrels`/`nnotes`/`nnote`
    (their side), `noffer` (what they offer me), and `sharing` (introspect MY
    posture — "what am I sharing with Sam?").
  - **UI**: default-sharing card + per-friend override matrix with
    inherited-vs-set rendering (Network), abbreviated "they share: …" line
    per connection, my-card editor, share pickers on task details and the
    note editor, relationship sharing in the person modal, mini friend
    avatars on shared records (hover for info, click for their card), and a
    "shared with you" Desk rail — live-queried from each friend's node, with
    collaborative checklist ticking and "⧉ fork to my desk" as the one
    explicit copy gesture.
  - Item shares mirror between a user's own peers (journal + LWW); grants
    stay node-local (they pair with the friend key minted on that node).

## 0.5.44 — 2026-07-28

### Fixed
- **Friend-connect probe could wedge the target node** (the 2026-07-28
  hosted-node outage). Three queries (network_search, /brain search,
  cascades) drive FROM episode_fts and probe episodes by `fts_rowid`,
  which was never indexed — every FTS match cost a full episodes scan,
  quadratic on common tokens like the connect probe's `q=hello`. Each
  timed-out retry stacked another uncancellable grinder on a runtime
  worker until the node stopped answering entirely. Schema **v45** adds
  `idx_episodes_fts_rowid` (both join directions are now point probes;
  EXPLAIN-plan regression test), and the friend-surface handlers
  (`/v1/network/search`, `/v1/network/fetch`) are spawn_blocking'd per
  the handler contract.

## 0.5.43 — 2026-07-28

### Fixed
- **Onboarding wizard looped back blank from its own "open the imports"
  button.** The leave-setup intercept treated every exit from #/welcome as
  abandonment — including the wizard's own step-4 CTAs — so a fresh
  hearthlaunch user who filled the forms and continued to imports got
  bounced to a blank re-rendered wizard (inputs were saved server-side;
  only the completion mark was missing). All three onward CTAs (open the
  imports / show me my last week / I'm all set) now mark onboarding done
  before navigating, which also retires the reminder banner.

## 0.5.42 — 2026-07-27

### Added
- **Checklist item edit.** Each checklist row now carries a ✎ next to the ×:
  it swaps the text for an inline editor (Enter/blur saves, Escape cancels; a
  blank edit is a no-op — deletion stays the explicit ×). Hover-revealed like
  the delete, accent on hover.

## 0.5.41 — 2026-07-27

### Added
- **Live HealthKit ingest for the iOS companion app** (spec:
  hearthloom-ios docs/server-implementation-spec.md; three ASKs).
  - `POST /v1/ingest/health` (scope `ingest`): device-streamed samples land
    in the new durable `health_sample` table (schema **v44** — uuid-keyed,
    so re-streamed batches are idempotent no-ops; response
    `{accepted, duplicates, workouts_new}`). Workouts mint episodes
    immediately, reusing the export path's body/title builder, keyed
    `workout:<HK uuid>`, trust `self`.
  - **Day-finalize consolidation pass** (`health_day_finalize` automation,
    daily, fully local): seals each closed day (device-timezone aware, 2h
    straggler grace) into its `health_day` episode via the SAME
    `apple_health::DayTable` aggregation as export.xml — live and export
    converge on the shared `day:YYYY-MM-DD` key, first-writer-wins.
  - `POST /v1/auth/session-from-key` (scope `read`): mints an `hl_session`
    cookie from a device PAT so the iOS webview renders the authenticated
    dashboard without re-prompting for a password.
  - Follow-ups noted, not included: Pulse "today so far" reading the
    durable table; health_day supersession by a later fuller export.

## 0.5.40 — 2026-07-27

### Changed
- **Provisioner-managed nodes hand sign-in back to the provisioner.** When a
  node is under an external provisioner's control plane
  (`HEARTHLOOM_PROVISIONER_SECRET` present — hearthlaunch tenants), the
  sign-in overlay no longer presents the confusing local password form:
  `/v1/auth/me` now advertises the provisioner's dashboard URL
  (`HEARTHLOOM_PROVISIONER_URL`) and the
  dashboard redirects there (with `?open=<node-origin>` so the provisioner
  can pick the handoff up and re-enter via the trusted-issuer token, which
  carries the right auth back). A "sign in with a password instead" link
  keeps the local path reachable — the user owns the substrate even when the
  provisioner is down. Self-hosted nodes are unaffected.

## 0.5.39 — 2026-07-27

### Added
- **Cross-node journal sync (operational-durability Phase 3 — the last
  phase).** Peers now exchange `op_journal` entries incrementally
  (`GET/POST /v1/sync/journal`, peer scope, seq cursors both directions).
  Apply is an idempotent replay keyed by `entry_id`; received entries land
  with actor `peer:<name>` (the episodes precedent), which is also the echo
  guard. Purges/deletes finally propagate: a `delete` tombstone at-or-after
  the local row's stamp removes the row on the other node — the ONE sync leg
  that deletes across nodes, LWW-guarded so a newer edit on the other node
  survives an older tombstone (and the next mirror cycle re-seeds the
  purging node with the survivor). The operational mirror gained a matching
  resurrection gate: a snapshot row older than a local delete-tombstone is
  skipped instead of re-inserted. Journal replication also makes cross-node
  restore possible (a task purged on one node is restorable from the
  other's copy of its journal). Older peers 404 the endpoint and the leg
  skips — wire discipline.

## 0.5.38 — 2026-07-27

### Added
- **Operational journal extended to notes (with body capture).** Note
  create/edit/archive/soft-delete now journal the notes_index row PLUS the
  markdown body (under a synthetic `__body__` key), so a note's content is
  recoverable even though the file is edited in place. `restore_note` rebuilds
  the index row and rewrites the file. Notes use soft-delete (status), so the
  soft-delete is the tombstone. All operational content (tasks, goals,
  self-model, privacy, notes) is now durably journaled.

## 0.5.37 — 2026-07-27

### Added
- **Operational journal extended to goals, self-model, and privacy rules.**
  Same durability as tasks: create/edit/delete now record full content
  post-images, hard-deletes (`remove_intent`, `remove_privacy_rule`) journal a
  delete-tombstone first, and `restore_intent`/`restore_privacy_rule` recover
  them. Closes the audit's remaining "primary mutable content, no journal"
  vulnerabilities. (Note body-versioning and journal-based cross-node sync
  remain.)

## 0.5.36 — 2026-07-27

### Added
- **Operational journal (append-only) for tasks + `restore`.** Every task
  create/edit/complete/uncomplete/checklist-change/purge now records a full
  content post-image to a new `op_journal` table (schema v43). A lost, edited-
  away, or purged task is recoverable: `POST /v1/tasks/{id}/restore`, and
  `GET /v1/tasks/deleted` lists recently-purged tasks. This closes the
  root cause of the 2026-07-27 loss (creation/edits left no recoverable
  record). 

### Fixed
- **Relationships peer-sync clobber.** `apply_operational` no longer
  `DELETE FROM relationships` + replace-all (which wiped any relationship the
  receiving node had that the sender lacked). It now merges per logical key
  (entity + kind + t_valid) under last-writer-wins — the last surviving
  instance of the replace-all bug class fixed in 0.5.34.

## 0.5.35 — 2026-07-27

### Fixed
- **Sync hotfix:** the new multi-master merge 500'd on the peer when a local
  row had a NULL `updated_at` (legacy data), so the operational mirror was
  refused (`mirror_ok:false`) and stopped syncing. The LWW gate now reads the
  local timestamp as nullable — sync resumes.

## 0.5.34 — 2026-07-27

### Fixed
- **Peer sync no longer loses tasks/notes (multi-master merge).** The
  operational mirror used to `DELETE FROM` + replace-all each table, so a
  task/note created or completed on one node was clobbered by the other's
  snapshot (data loss + reverted completions). It now does a per-row
  last-writer-wins MERGE keyed by `id` (newer `updated_at` wins), and never
  deletes rows the peer lacks — both nodes are authoritative, so changes
  from either side reconcile instead of overwriting. Hard deletes still
  don't propagate (soft-delete via status is the tombstone).

## 0.5.33 — 2026-07-26

### Changed
- **Adding a checklist item keeps focus in the input** — after pressing Enter,
  the cursor returns to the add-item field so you can type the next one.

## 0.5.32 — 2026-07-24

### Changed
- **Task cards drop the kind label; the completion button shows it instead.**
  The redundant "plain/checklist/workout/form" text is gone from the card
  meta — the left button now carries a kind-appropriate icon (✓ plain,
  list checklist, dumbbell workout, clipboard form).

## 0.5.31 — 2026-07-24

### Added
- **Mobile-responsive masthead/nav.** At phone widths (≤680px) the primary
  nav collapses behind a ☰ toggle into a full-width drawer (Visualize expands
  inline), the utility cluster compacts (Ask becomes icon-only, theme/rewind
  hidden), and slide-in panels fill the viewport — no more horizontal
  overflow. Groundwork for the iOS webview shell.

## 0.5.30 — 2026-07-23

### Added
- **Clickable links in tasks.** Bare http(s) URLs in a task description or a
  checklist item now render as clickable links (open in a new tab). Links
  coexist with @mentions in descriptions; only http/https is linked, the
  text stays escaped, and clicking a link in a checklist item doesn't toggle
  the item.

## 0.5.29 — 2026-07-23

### Added
- **Completed tasks drawer.** The Desk now has a "completed" drawer showing
  everything finished today plus up to 10 more recent, newest first — each
  card shows the date it was finished. Un-checking a completed item brings
  it back to the desk as an open task (new `/v1/tasks/{id}/uncomplete`;
  the original completion episode stays in the record).
- **Checklist tasks open instead of completing.** A checklist card now leads
  with a list icon that opens the checklist (check/add/delete items); a
  "Complete Task" button inside finishes it, and warns first if any items
  are still unchecked — a chance to review before closing it out.
- **Backlog and completed are reachable.** The backlog, completed, and
  archive drawers sit together under the task list.

## 0.5.28 — 2026-07-23

### Added
- **Delete a checklist item.** Each item now has a × that removes it,
  behind a styled confirm modal (the check/uncheck box is unchanged).
- **Checklist progress on the card.** A checklist task shows "x of y done"
  in its Desk card meta, updated live as items are checked or deleted.

## 0.5.27 — 2026-07-23

### Added
- **New tasks float to the top.** A just-added Desk task now animates in
  at the top of the list (it grows in while the cards beneath roll down),
  then settles into its real sorted position on the next paint / reload.
- **Checked checklist items are crossed off.** Ticking a checklist item
  now strikes its text through immediately (and on reload).

### Fixed
- **Checklist paste split now handles every line ending.** A pasted list
  using CR-only (classic-Mac) or Unicode line/paragraph separators is now
  split into items too — previously only LF/CRLF split, so some pastes
  landed as one long item.

## 0.5.26 — 2026-07-23

### Added
- **Checklist tasks accept a pasted list.** Pasting multi-line text into
  a checklist's "add an item…" box splits it into one item per line —
  trimmed, with a leading list marker stripped (bullets `- * • · – — +`,
  numbers `1.`/`1)`/`(1)`, and markdown checkboxes `[ ]`/`[x]`); blank
  and marker-only lines drop out. The add-one-at-a-time flow (type +
  Enter) is unchanged; a single-line paste still adds one item.

## 0.5.25 — 2026-07-22

### Added
- **Ember pages flow continuously** — the sandbox reports its content
  height (`hearthloom-height` postMessage; hearth.js auto-observes) and
  the shell sizes the iframe to it, so there's no inner scrollbar; the
  page scrolls in the dashboard's own flow.
- **Ember → host version dependency** (npm `engines` pattern): manifest
  `requires: { host: ">=X.Y.Z" }`. Install is refused when the running
  hearthloom is older; the gallery and `ember install` say "needs
  hearthloom ≥ X — upgrade first", and `ember install --upgrade-host`
  upgrades the host then proceeds.
- **Host self-update**: `GET /v1/version` (reads the release channel in
  the hearthlaunch well-known doc, cached 1h) and `POST /v1/upgrade`
  (downloads the platform build, sha256-verifies, atomically replaces
  the binary, restarts via launchd; refused on hosted nodes). CLI
  `hearthloom upgrade [--check]`. Degrades cleanly until the channel is
  published (shows "up to date").
- **Hamburger version + upgrade UI**: the ☰ menu shows "New version
  (X) available →" (with a badge dot) or "✓ running the most recent
  version" under the record counter; the link opens a `#/upgrade` view
  (current vs latest, changelog, one-click self-update).

### Changed
- **Treemap labels** (chart-svg): per-tile font sizing + ellipsis
  truncation to fit each tile, with a much lower size floor — far more
  tiles are labeled without a mouseover (the instant tooltip still
  covers the tiniest ones).

## 0.5.24 — 2026-07-22

### Added
- **Declarative ember configuration**: manifest `config[]` ({key,
  label, type: string|number|boolean|list, default?, help?}) renders as
  a "configure…" form on the ember's Integrations card and saves into
  the ember's own `config` KV (schema-checked — the form can't be
  repurposed as arbitrary KV writes; mirror-sync carries settings to
  the peer). Embers just read KV; no settings UI to build.
  hpresence 0.6.0 is the first user: sampling interval, ignored apps,
  tracked browsers, and a never-record domain exclusion list.

## 0.5.23 — 2026-07-22

### Added
- **`ui.card[]` extension point**: embers can put links on their own
  Integrations card ("View presence data →") — the right home for a
  destination that shouldn't crowd the top nav or Visualize. Card
  pages participate in the dial capability like every other entry.

## 0.5.22 — 2026-07-22

### Added
- **chart-svg `treemap` type** (`nameKey` + `valueKey`, squarified row
  packing, labels only where they fit, share-of-total tooltips) — the
  Ask RLM and ember pages can both emit it.
- plugin-guide: embers using `/assets/chart-svg.js` must style the
  chart text classes locally (the dashboard stylesheet never loads in
  the sandbox; unstyled SVG text renders black — the hpresence label
  bug).

## 0.5.21 — 2026-07-22

### Fixed
- **Dark heatmaps in ember pages**: chart-svg's heatmap paints cells as
  `--chart-heat` at value-scaled opacity, and that variable was
  missing from the sandbox palette handoff — unset SVG fill is BLACK,
  so the Presence heatmap rendered as a near-opaque dark sheet. The
  handoff now carries every chart variable including `--chart-heat`
  (app.js pages and Desk widgets both).

## 0.5.20 — 2026-07-21

### Added
- **The Dial for embers**: a Visualize/nav/hamburger ui entry may
  declare `"dial": true` — the shell mounts the REAL Dial above the
  sandboxed iframe and streams `{type:"hearthloom-timespan", from, to}`
  in on every settle (plus once at load). Embers get core-quality time
  scoping without the sandbox ever loading core code. The palette
  handoff now carries `--chart-1..8`, so ember pages can load the
  pre-auth `/assets/chart-svg.js` and render house-themed charts.
- Cross-project references scrubbed from source/comments (chart-svg,
  rlm, a placeholder, a doc-comment name).

## 0.5.19 — 2026-07-21

### Added
- Manifest `runner: "single" | "per-node"` (additive): `single`
  (default) keeps the single-runner lease for mirror-sync'd sidecars;
  `per-node` opts out for embers whose duplicates are MEANINGFUL —
  presence samplers being the canonical case (each machine's presence
  is its own fact). hpresence 0.2.0 uses it with host-scoped state and
  per-(machine, day) episode refs, making multi-computer setups safe.

## 0.5.18 — 2026-07-21

### Added
- **Version visibility**: the ☰ episode counter now reads
  "N episodes · vX.Y.Z"; the Peering page shows what version the peer
  runs (carried on the heartbeat both directions, additively).
- **Peer-ember awareness**: Integrations → embers shows an "on your
  other node" section — embers installed on the counterpart render as
  informational cards ("running there", why they live there by
  placement, "its data syncs here either way" for mirrored ones) with
  NO update/manage actions, so a cloud node can't be asked to touch a
  local-only ember and the user isn't left guessing. New peer-scope
  `GET /v1/sync/plugins/installed` + session `GET /v1/plugins/peer`
  proxy (60s cache; degrades honestly when the peer is unreachable or
  older).
- Gallery cards no longer show a "reviewed" chip derived from
  cloud-eligibility (wrong signal); review status still shows at
  install time from the verified counter-signature.

## 0.5.17 — 2026-07-21

### Fixed
- **The "isn't fully set up yet" banner on a 91k-episode record**: the
  onboarding hero judged freshness before the cold post-restart
  /v1/stats returned, read the unknown count as zero, and never
  re-checked. It now only renders once stats has loaded, and re-judges
  when the counts arrive.
- **Counter-signature verification vs served timestamps**: a registry
  may sign `approvedAt` at RFC3339 second precision but serve it with
  fractional seconds, so verbatim payload reconstruction failed on the
  first real registry install. Both clients (daemon registry_client +
  CLI) now verify against the served string AND the seconds-normalized
  form.
- First real publish completed end-to-end: hpresence 0.1.0 published to
  a registry (reviewed + counter-signed) and installed via `ember
  install hpresence` — keygen → publish → approve → search → verified
  install, all proven.

## 0.5.16 — 2026-07-21

### Added
- **The ember gallery** (Integrations → embers, now the LAST section,
  beneath imports): plain-language installed cards ("can see", on/off,
  "running here / on your always-on node", update-available badges) and
  an "available from the hearth" registry browse with search and
  one-click add — scope approval stays a deliberate human step. The
  folder/zip sideload flow is demoted to an "install one you built
  yourself" details block.
- **Daemon-side registry client** (`registry_client.rs`): the spec-§5
  verify chain (sha256 + Ed25519 + counter-sign) now lives in the
  daemon behind `GET /v1/plugins/registry/index` (60s cache;
  `context=cloud` auto-appended on hosted nodes) and
  `POST /v1/plugins/registry/stage`. Cloud policy is ENFORCED at stage
  time: hosted instances refuse non-eligible, non-counter-signed, and
  placement-local embers.
- **Placement + the single-runner lease**: manifest `placement:
  local|cloud|any` (localOnly = legacy alias for local); a mirror-
  sync'd sidecar ember runs in ONE place across a pair — the running
  node heartbeats a reserved `__runner` key in the ember's mirrored KV
  (60s tick), the peer stands down on a fresh foreign lease and takes
  over when it goes stale (~10 min). Plugin self-storage rejects
  `__`-prefixed keys. No migration: the lease rides plugin_kv and the
  existing sync leg.
- CLI: with `--url`, `ember install/update` stage on the TARGET node
  (its policy, its verification), then approve scopes locally — the
  widening guard applies there too.

## 0.5.15 — 2026-07-21

### Added
- **`ember update [name] [--check] [--yes]`**: checks installed embers
  against the registry (semver-aware) and updates outdated ones through
  the full verification chain. Guards: an installed version the
  registry never published is a LOCAL build — reported and skipped,
  never force-matched by name; and an update requesting scopes beyond
  the current grant always prompts with the delta, even under `--yes`
  (scope widening never rides an unattended update). Origin-pinning
  (recording which registry supplied a package) noted as
  the follow-up.

## 0.5.14 — 2026-07-21

### Added
- **Ember registry commands**: `ember search/info/install/uninstall`
  against the LIVE hearthlaunch registry by default (`--registry <url>`
  for any registry serving /.well-known/hearth-registry; feature-detect
  degrades to `<url>/registry/v1`). Install implements the registry
  spec's §5 client contract: resolve → download → sha256 verify →
  publisher Ed25519 release-signature verify → registry counter-sig
  verify when present ("registry-reviewed") → show scopes and ask
  (`--yes` for scripts) → stage through the daemon's existing
  upload+install path. The human scope gate survives the CLI.
- `docs/cli.md` — the full command reference, one example + explanation
  per command.

### Changed
- `hearthloom --help` lists commands alphabetically.

## 0.5.13 — 2026-07-21

### Added
- **The CLI operator + capture layer** (ops.rs; README "The CLI"):
  `auth login/status/logout` — password sign-in mints a CLI-owned admin
  PAT (`cli:<host>`, login-keychain-stored, auto-sent thereafter),
  un-stranding the CLI on auth-locked nodes; global `--url` to target
  any owned node (remote never auto-spawns — bench's missing --url
  falls out of this) and `--json`; `status` (one screen: version,
  record, vault, thinking incl. delegation, peer); `doctor` (the
  debugging playbook as checks: orphan daemons, launchd target, version
  skew, auth reach, model, WAL bloat, PATH); `task add` + `note
  new/list` ($EDITOR) capture; `key mint/list/revoke`; `vault
  status/unlock/lock` + `export` (polls, downloads the zip); `sync
  [--now [--full]]`; `ember validate/pack/list/logs` (dev tools — the
  validator IS the daemon's parser; installs remain a dashboard human
  act); `notify`; `logs -f` (ANSI-stripped); `completions
  bash|zsh|fish`.
- `scripts/install.sh` now ensures `~/.local/bin` is on PATH
  (idempotent profile append).

## 0.5.12 — 2026-07-20

### Changed
- **Plugins are branded "embers"** across the dashboard and the
  developer docs; the manifest's canonical name is `hearthember.json`
  (`hearthplugin.json` still accepted). Wire and disk identifiers
  (`/v1/plugins`, the plugins tables, `~/.hearthloom/plugins/`) are
  unchanged and frozen — brand on the surface, stable protocol
  underneath (the Memories/#browse precedent).

## 0.5.11 — 2026-07-20

### Added
- **The plugin architecture, shipped** (design docs/plugins.md
  2026-07-16; approved plan executed in full). A plugin is a sidecar
  process with a scoped PAT — never in-process code:
  - v42: `plugins` registry + `plugin_kv`; package format =
    `hearthplugin.json` + `bin/<os>` + `ui/` (dir or zip); local
    install with human scope approval on Integrations → plugins. NO
    central registry, NO CLI installer — distribution is deferred to
    the provisioner against this package format.
  - THE PLUGIN CEILING: plugin-bound keys are default-denied down to a
    scope-mapped route table (read/ingest/notify only; /v1/ingest
    re-stamps the actor to `plugin:<name>`).
  - Daemon-mediated self-storage (`/v1/plugins/self/kv|files`) under
    `~/.hearthloom/plugins/<name>/`, exported minus each plugin's key
    file; `sync: mirror` plugins replicate KV (LWW) + data files
    (fingerprint, newer-mtime-wins) over the new `/v1/sync/plugins`
    peering leg.
  - Manifest-declared UI: one top-nav entry, Visualize/hamburger items,
    Desk widgets — all rendered as sandboxed iframes with a 12h
    plugin-scoped token handed via postMessage; credential-less CORS
    makes opaque-origin fetches work without touching session auth.
  - Reference plugin: **[hpresence](https://github.com/metavert-io/hpresence)** (its own repo — the
    exact third-party path), the presence sampler: frontmost app +
    idle only, one `presence_day` episode per day, ingest-scope-only,
    all four UI hooks. E2E-verified on a scratch daemon: install →
    launchd sidecar sampling → scope 403s → forged-actor re-stamping →
    uninstall (unit removed, key revoked, data kept).

## 0.5.10 — 2026-07-20

### Added
- **Interpretation failures surface on the Integrations cards** (Jon:
  "if they were classed as failed, we should capture and report those
  errors"). A poison batch (unparseable LLM answer) used to mark its
  episodes `extracted=2` and they silently left the "N to go" count —
  never interpreted, never retried, invisible. Now: the failure reason
  is captured per source (`extract.<source>.last_error`), the card
  shows "⚠ N couldn't be interpreted — <why> · try again", and the
  retry link (`POST /v1/integrations/extraction/retry-failed`) puts
  them back in the queue. `/v1/integrations/imports` entries gain
  additive `failed` + `error` fields (and appear even when pending=0
  so failures can't hide behind a finished-looking card).
- Known limit: failure marks are node-local — a
  delegating laptop doesn't yet see failures that happened on its
  always-on peer; replicating failure state through the verdict sync
  is the follow-up.

## 0.5.9 — 2026-07-19

### Fixed
- **The interpreting card tells the truth now** (Jon watched "611 to
  go, ~7m left" sit frozen for hours): a keyed local node that has
  DELEGATED its LLM passes to the always-on peer no longer shows a
  local-throughput forecast — the card says "interpreting on your
  always-on node — N to go (progress lands here as it syncs back)",
  because a delegating node's backlog drains at the peer's pace, in
  jumps, as extraction verdicts replicate. `/v1/integrations/imports`
  gains an additive `llm_delegated` field.
- **The 🧠 status lines update live**: the 5s imports poll only
  refreshed the run-button labels; the "N to go" paragraphs were
  painted once at mount, so the counter only moved on a page reload.
  They now update in place from every poll.

## 0.5.8 — 2026-07-19

### Fixed
- **The /v1/stats starvation** (the fourth layer of the tenant onion,
  found by symbolized live stack traces): the masthead counter polls
  /v1/stats from every open dashboard tab; the handler ran eight
  whole-table aggregates synchronously on a runtime worker, and
  `top_entities`' vault guard — a correlated `NOT EXISTS` probing the
  full episodes table once per episode_entities row — took 36s+ per
  call once the tenant's 2GB record outgrew its 1GB page cache. A
  train of uncancellable stats calls held the store lock nearly
  continuously: the laptop's push decayed 18k → 135 episodes/hour and
  the node 502'd for four hours while `/health` starved (three of four
  workers eaten: the grinder, a gated waiter, and the monitor tick).
  Fixes, each independently sufficient:
  - **v41 migration**: `idx_episodes_private_id` partial index; both
    vault guards (top_entities, dossier count) rewritten to
    `episode_id NOT IN (SELECT id FROM episodes WHERE scope =
    'private')` — one indexed read of the small private set instead of
    219k random probes.
  - **/v1/stats is cached** (60s, keyed by vault state) and computed
    via `spawn_blocking` — a slow stats can no longer park a runtime
    worker, and a polling tab costs one query per minute.
  - **The monitor loop** (60s ticks) does all store reads/writes and
    its `ps` shell-out through `spawn_blocking` — it was the third
    parked worker in every wedge.

## 0.5.7 — 2026-07-19

### Fixed
- **v40 backlog partial indexes**: the scope-classification, extraction,
  and embedding-backfill candidate queries full-scanned episodes/chunks
  per call — on the freshly-synced tenant each call read the whole
  1.5GB db under the store lock (PassClock caught `run_intents:
  630632ms` and multi-GB reads in classify/extract). All backlog
  lookups are now O(backlog), not O(record).
- **The store gate**: an outermost middleware caps concurrent
  store-touching requests at 2 (streams and /health exempt). Store
  handlers block runtime workers on the lock inline, so with 4 workers,
  4 concurrent requests parked the whole runtime — the IO driver went
  unpolled and even /health stopped answering. The excess now queues
  asynchronously, off the workers; the node answers /health during ANY
  grind.

## 0.5.6 — 2026-07-19

### Fixed
- **The store mutex is FAIR** (parking_lot FairMutex): 0.5.5's
  well-behaved passes still starved the node — the unfair std mutex let
  the grinding pass re-win the lock on every release, so the four
  runtime workers stayed parked in handler tasks and the accept backlog
  never drained (verified live on the tenant: listener bound, ~35
  connections queued, zero served for 20+ minutes, loopback included).
  FIFO handoff hands each release to the longest waiter — handlers get
  through between every consolidation batch. Fairness bounds ordering,
  not hold length; the small-batch rule stands.

## 0.5.5 — 2026-07-19

### Fixed
- **Consolidation survives a bulk-sync backlog**: `run_intents` chunks
  its watermark IN-lists (≤500 ids) — a 48k-episode sync delivery blew
  SQLite's 32766-bound-variable cap and aborted EVERY consolidation
  cycle on the receiving tenant, which therefore never finished its
  boot grind and never served. A failing intents pass now skips, never
  kills the cycle.
- **THE PASS CONTRACT (1-vCPU driver starvation, the real fix)**: every
  consolidation pass is either spawn_blocking'd whole (intents, sweeps,
  opportunity scan, note settling, workout metrics, me-detector, brain
  index) or awaits naturally; long lock holds batch small with 40ms
  breaths (location backfill now 250-episode laps instead of one
  5000-body hold). A single long store-lock hold parked every runtime
  worker behind the unfair mutex, the tokio IO driver went unpolled,
  and the node 502'd while "working" — worker_threads=4 (0.5.4) was
  necessary but not sufficient.

### Added
- **Per-pass instrumentation**: each consolidation pass logs its
  elapsed wall time (`consolidation pass <name>: <N>ms`) — a grinding
  node names its hog in one cycle's log.

## 0.5.4 — 2026-07-18 (tag only)

- Fix: 4 runtime workers regardless of core count — 1-vCPU tenants
  starved the accept loop into 502s during consolidation (see 0.5.5).
- Sync: 60s failsafe retry after a failed cycle — interrupted pushes
  resume without waiting out the 5-min tick.

## 0.5.3 — 2026-07-18 (tag only)

- Sync: heartbeat at cycle start + every 25 push batches — the
  counterpart's inbound card stays live during long pushes.

## 0.5.2 — 2026-07-18 (tag only)

- Peering: re-offer-everything as a real button behind a styled confirm.

## 0.5.1 — 2026-07-18

### Changed
- **Export always survives the killswitch** (supersedes allow_export
  gating): a restricted node's screen carries unlock-vault → prepare →
  download, so a user in a grace period can always take their data.
  `/v1/vault` joins the killswitch allowlist for exactly this path.
- **Streaming restore upload**: `/v1/import/restore` streams the zip to
  disk chunk-by-chunk with no body-size cap — multi-GB exports/imports
  are the expected norm, never buffered in memory. (Export already
  streams both directions: incremental zip build, streamed download.)

## 0.5.0 — 2026-07-18

### Added
- **Full export** (Privacy page; vault must be UNLOCKED): one zip that
  rebuilds the whole system on a fresh node regardless of which node
  made it — consistent db snapshot (sessions stripped, owner's login
  preserved), readable tables/*.json hierarchy, and every referenced
  file. Background job with live progress + ETA and a download button.
- **Restore** (onboarding wizard, fresh nodes only): upload an export
  zip → files + db staged → daemon restarts through the boot-time swap;
  sign in with the exported record's credentials.
- **THE classification contract** (CLAUDE.md "Full export"):
  build-failing tests force every table (core TABLE_CLASSES) and every
  home-root dir (daemon DIR_CLASSES) to be classified Exported or
  Excluded-with-reason; unknown dirs export by safe default with a
  manifest warning. New integrations can't dodge the exporter.
- Killswitch honors `allow_export` on `/v1/export/*` (the provisioner
  contract lands).

## 0.4.0 — 2026-07-17

Extraction verdicts (v39; design locked in the design log 2026-07-17).

### Added
- **Verdict ledger**: every LLM extraction result is recorded per episode
  (entities, tier, model) and links REGENERATE from verdicts — the
  replication channel link-shaped outputs never had.
- **Verdict replication**: `/v1/sync/extractions` exchange + the
  `extraction.applied` bus topic — interpretation lands on BOTH nodes,
  and applying a peer's verdict marks the episode extracted, so only one
  node ever spends per episode (fixes the two-keyed double-spend).
- **Tier re-runs**: "re-interpret at high quality" per source — new
  verdicts supersede weaker ones as a diff (stale links removed, never
  piled up); `POST /v1/integrations/extraction/rerun`.
- **Tri-class LLM resilience**: transient errors retry with backoff and
  auto-resume via the pending pool; unparseable batches are marked
  failed and never block the queue; billing/credential failures STOP all
  spend, raise a critical bell notification, and pause visibly — resume
  is explicit (AI provider card button or key re-save).
- **Fleet visibility**: `GET /v1/provisioner/status` gains an additive
  `degraded` array ({component, class, since, detail}) — llm-blocked and
  sync-failure-streak first; distinct from the killswitch fence.

## 0.3.3 — 2026-07-17

### Added
- **Onboarding completion loop**: leaving #/welcome mid-setup gets one
  gentle confirm modal; an abandoned wizard shows a dismissable reminder
  hero on every page ("stop reminding me" persists server-side); Settings
  gains **New User Mode** (re-enables the wizard + banner, offers to jump
  to the welcome screen) and a "who you are" identity-claim section — the
  onboarding data not captured elsewhere. State lives at
  GET/POST /v1/onboarding ("" | active | done | dismissed); established
  records (>1000 episodes) are grandfathered out of the fresh-record nag.
- **Integrations polish**: Claude.ai and ChatGPT are separate cards;
  "found in Downloads" overflow collapses into a scrollable review modal
  (max 2 inline rows); cards sort alphabetically.

## 0.3.2 — 2026-07-17

The two node-side launch gates for the provisioner (its 2026-07-17 asks):

### Fixed
- `/v1/provisioner/*` is exempt from the session gate (it
  self-authenticates via X-Provisioner-Token) — on auth-locked tenants
  the control plane answered 401 "sign in required" before the
  control-token verifier ever ran.

### Added
- Browser login handoff: `POST /v1/auth/login` now accepts a
  form-encoded body (top-level form POST of `issuer_token`) and, for
  form/HTML requests, sets the session cookie and 302-redirects to `/` —
  "open my brain" lands the user in their app. JSON callers keep the
  JSON contract.

## 0.3.1 — 2026-07-16 (tag only)

Additive fleet-health fields on `GET /v1/provisioner/status`
(db_bytes, unread_notifications, auth_locked, last_peer_sync,
llm_configured) + `scripts/build-tenant-image.sh` (tenant images build
from release tags only). First tenant Docker image.

## 0.3.0 — 2026-07-16

Notifications + the provisioner control plane (design locked in
the design log 2026-07-16; reviewed by Jon, all six decisions resolved).

### Added
- **Notification queue** (v38): masthead 🔔 + panel; hints never data;
  upsert by (origin, dedupe_key); internal producers (peering paired /
  first sync, friend link, LLM key adopted, archive imports done,
  sync-failure streak, killswitch transitions); `POST /v1/notifications`
  for plugins behind the new `notify` PAT scope; structural link
  allowlist (own node / paired peer / provisioner-registered domains —
  reject, never strip); two-way peer replication (telemetry pattern,
  LWW read/dismiss) + `notification.created` bus topic.
- **Provisioner control plane** (structurally optional — exists only when
  HEARTHLOOM_PROVISIONER_SECRET is set at the machine level): HMAC
  control tokens (purpose=control, exp ≤300s, single-use jti) verified
  above and independent of ALL API keys, admin included; routes
  killswitch / notify / link-domains / status.
- **Killswitch**: the surface shrinks to notifications, key list+revoke,
  auth, the shell, /health, and the control plane; everything else — UI
  and API — answers HTTP 402 carrying the activator message + link;
  dedicated dashboard screen; provisioner-settable allow_export (node
  default true; the provisioner policy sets false).

## 0.2.0 — 2026-07-16

The audit-driven batch.

### Added
- **Markdown vault importer** (Obsidian / Logseq / Reflect Open):
  `.md` folders become live notes — wiki-links, frontmatter tags/dates,
  images preserved; vault read in place, upsert on re-import. Dual-verb
  Integrations card: import as notes, or **mount as virtual source** and
  stay in your editor.
- **Rewind rescue adapter**: the remote-killed lifelogger's stranded
  SQLite → screen-time day episodes (top apps as entities) + recorded
  conversation transcripts. Schema-drift-tolerant; encrypted installs get
  exact sqlcipher export instructions.
- **`hearthloom bench`**: P50/P95 latency over the live HTTP query surface,
  seeded from the record's own entities — the regression guard on
  "retrieval is the product" (and it immediately flagged hybrid search's
  vector leg as the next scaling item).
- **Agent access card** (Integrations) + `docs/agent-surface.md`: the
  read-only-by-construction contract, made visible — keys and scopes,
  friend-key reads, pending agent proposals.
- **Plugin architecture design** (`docs/plugins.md`, design locked):
  sidecar processes over scoped PATs; two-tier index (reviewed+signed
  central via the provisioner / caveat-emptor self-install).
- **First-run wizard grown up** (`#/welcome`): identity claims first (name
  + scoped emails — the step that makes every source resolve to one
  human), instant local kindling (AI coding sessions, browsing history,
  a git repo — no permissions, search works in minutes), then provider /
  peering / the big imports, with a "show me my own last week"
  first-value moment.
- This changelog, semver discipline, and tagged releases.

## 0.1.0 — 2026-07-07 … 2026-07-15 (retrospective)

- **The substrate**: episode-sourced bi-temporal knowledge graph in one
  SQLite file; append-only episodes, reversible merges, provenance
  everywhere; 37 schema migrations in nine days.
- **Ingestion**: 13 adapters (git, ICS, mbox w/ Gmail label strata,
  Claude/ChatGPT logs, Claude Code, iMessage, Apple Photos, Chrome,
  Substack, Apple Health, Facebook, LinkedIn, ChatGPT full export) +
  Notion importer, inbox drop folder, Downloads auto-detect, upload on
  every card.
- **Retrieval**: hybrid FTS+vector (local ONNX), temporal recall,
  capped traversal; the RLM deep-query engine (Ask) with multi-turn
  threads, inline charts, action prefills.
- **The dashboard**: Desk (tasks/notes/goals), Relationships, Memories +
  the Dial, Day, Search, Galaxy/Constellation, Atlas, Loom, Pulse,
  Biography, Ribbons, Tend, Rewind reel — embedded, offline, no CDN.
- **Privacy**: the vault (locked by default, zero leakage), privacy
  rules, scope guard on every read surface, sealed secrets.
- **Cognition**: idle-time consolidation (digests, chapters, extraction,
  classification, cascades, self-model, opportunities, merge candidates),
  multi-provider LLM (Anthropic/OpenAI) with per-tier models.
- **Two nodes**: login layer, peering (episodes both ways, operational
  mirror, scope LWW, telemetry exchange, LLM key-sync via sealed box),
  the push bus (notify-then-fetch SSE event hints), virtual sources
  (HearthFS mounts, mbox archives, health vquery), federation groundwork
  (friend keys, grants, /brain manifest).
- **Agent surfaces**: 4-tool MCP, scoped PATs, BRAIN.md, SKILL.md,
  change feed.
