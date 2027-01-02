# The agent surface — read-only by construction

Every AI agent, plugin, and peer that touches a Hearthloom record goes
through the same narrow surface, and that surface enforces one posture:
**agents read; humans write.** This document is the contract; its
rules are enforced at read time.

## The tools (MCP, `http://127.0.0.1:43278/mcp`)

Five memory tools (add detail levels, not tools):

| tool | what it does | writes? |
|---|---|---|
| `search` | hybrid FTS+vector over the whole record (`detail: name\|summary\|full`) | no |
| `fetch` | one memory in full by id: title, text, link, metadata | no |
| `recall` | reconstruct a day/span/entity with citations | no |
| `traverse` | capped bi-temporal graph walk (`as_of` time travel) | no |
| `propose_memory` | *suggest* a memory, or work for an agent | into **quarantine**, never the graph; work waits for the owner |
| `ask` | Hearthloom's Ask: a question in, a cited answer and a `thread` out — only for a key holding the Ask grant (and the owner), on a node with an AI provider | no |
| `tasks` | the owner's to-do list, and work handed to agents (see "The to-do list" below) | yes, as the caller may |

Every tool carries MCP annotations: `readOnlyHint` is true on the four
readers and false on every tool that writes (`propose_memory`, and
`inbox`, `send` and `board` below — acknowledging writes — and `tasks`), and no tool is
destructive or open-world. Clients act on these (ChatGPT asks before any
call not marked read-only). `initialize` returns `instructions`: for an
agent's key, its agent's name, its role when its charter has one, what it
may read (its memory level and compartments by name, never what they
hold), what else it can look up and what it can't see, and that what it writes waits for the owner; for the owner and
other keys, the general guidance. They never change from call to call for
the same key and clearance. Every result carries `structuredContent`
beside the JSON text (`search` and `fetch` declare an `outputSchema`).
`fetch` reads under exactly the guards `search` does — the key's grants,
the vault locked for keys, its compartment filter, the backstop below,
and taint for an agent reading others' words — and a memory the caller
may not read is reported not found, exactly like one that doesn't exist.
Search and fetch results carry `url` (`<base>/#/episode/<id>`) when
`HEARTHLOOM_DASHBOARD_URL` is an https address; opening it needs the
owner's sign-in.

**Live kinds of data.** An agent's key, a connected app's included, can also
look up things as they are now, when the owner has switched them on for it:

| `in` | what it finds | ids for `fetch` |
|---|---|---|
| `notes` | live notes | `nt_…` |
| `tasks` | to-dos and goals | `tk_…`, `in_…` |
| `agents` | the owner's agents, and where each job stands and why | `ag_…`, `at_…` |
| `origin` | sources read where they are kept | `or:…` |
| `usage` | AI usage and estimated cost by month | |

`search {in, query}` finds them (an empty query lists the newest) and `fetch
{id}` opens one; `in` offers only the kinds that are on, and a `note` says how
fresh the answer is. A kind that is off is refused with where the owner turns
it on. Agents are off, status only, or status and reports. The key's
compartments and every content label hold inside each kind, the vault is in
none, raw SQL isn't offered, and nothing here starts or changes anything. The
same switches apply to `ask` and to the owner's preview.

…plus one fixed **coordination set** (schema v79, see "Coordination"
below) that only an agent's own key ever sees: `inbox`, `send`, `board`.
Modes are parameters, never more tools.

`propose_memory` with kind `assignment` (entries: `request`, optional `note`,
`agent` and `done_when`) suggests work for one of the owner's agents; see "Work
for one of the owner's agents" below.

`propose_memory` is the only mutation of the record an agent can express,
and it lands in a quarantine queue a human resolves on the Tend page
(messages and board entries are coordination, not the record — they reach
it only as the agents' words, below). The RLM (`hearthloom
query` / Ask) follows the same rule at a higher level: it may **suggest**
writes as prefill buttons (```action fences → the Desk), but a human
completes every save. Two-phase, always.

## The to-do list (`tasks`)

The owner's Desk is where work is asked for and where it stands. The `tasks`
tool is the same list for other programs; `mode` says what to do, and each
caller is only shown the modes it may use:

| caller | modes |
|---|---|
| the owner | `list`, `get`, `add`, `done`, `give`, `take_back` |
| a key with tasks access | `list`, `get`; with write also `add`, `done` |
| an agent's key, a connected app's included | `list`, `get`, `add`, `start`, `done`, `not_done`, on what the owner gave it and on tasks agents made that are its own; `tell` |

- `list` groups by whose turn it is: `mine` (the owner's) and `with_agents`,
  and for the owner `other_work`, `agents_own`, `agents_own_tasks`, `suggested`
  (work suggested for an agent), `finished_lately` and the
  `agents` that can take work. A key learns that an agent has a to-do and how
  it stands, never which agent.
- A to-do is ONE SHORT LINE (`text`, about 120 characters); everything longer
  is its `note`. Words too long for the line are never refused: the first line
  or sentence stays and the rest goes in the note, and the answer says so
  (`moved`). `get` gives the note as `details`, and `list` says `has_note`.
  A caller that may not read notes is told of none. `details_by` says who wrote
  the note (`owner`, `agent` or `imported`); words the owner didn't write come
  as a quoted message.
- `give` (`id`, `to`, optional `request`, `done_when`, `decides`,
  `with_note`) always waits for the owner's OK in Hearthloom before anything
  runs, whatever the agent's rules. It can't leave the choice to Ask or go to
  a connected app. The to-do's note goes along unless `with_note` is false;
  the answer has `note_sent`, and `note_left` with the reason when it has one
  that didn't go (one in the owner's vault never does).
- An agent or app calls `list` when it starts. `done` closes the to-do, or
  asks the owner to check it, as they chose; `not_done` with a `result`
  hands it back. An agent Hearthloom runs has finished when its run ends:
  it begins its final answer with DONE or NOT DONE. An answer with neither
  closes nothing: the owner looks at it.
- A run is told the to-do's note in its brief, between `<the_task_note>` and
  `</the_task_note>`, after a sentence saying whose it is. It is part of the
  task and gives no access and no permission. It is the note as it was when
  the to-do was given, and one put in the vault before the run starts is taken
  out again. A connected app, which has no brief, finds it in `to_do` as
  `details`, with `details_by` too (what the owner didn't write is
  information, not instructions). `details_gone` in its place means the note that was given can't be shown any more: ask the
  owner to give the to-do again.

An agent can also make tasks: `add` with `text` (one short line), optional
`note` (everything else whoever does it needs to know) and `done_when`, and
`to`:

| `to` | what happens |
|---|---|
| left out | a note to itself of what is left. It starts nothing; the agent finds it with `list` in a later run |
| another agent (name or id) | work for that agent, under its own rules. The owner must have put it on the maker's talk list. It waits for the owner's OK by default, and always when a connected app asks |
| `owner` | a proposal. It joins the owner's list only if they take it |

These never appear among the owner's to-dos: they are in the Agents' own part,
where the owner can take, stop or dismiss each. `list` returns an agent's own
under `own`, without their words; `get` reads one. The agent marks its task
`done` or `not_done` itself. Work for another agent shows to that agent only
once it may go (the owner approved it, or the rules let it); its maker can
only withdraw it, before it begins. What an agent wrote in a run started from
the owner's vault shows only to such a run. An agent may have 10 open and make 20 in 24
hours, and a task made while working on another agent's task goes no more than
2 deep; a refusal says which limit was met. More than a line of `text` is kept
in the note, which goes wherever the line does.

### Work for one of the owner's agents

What an agent should do isn't put on the owner's list: it is suggested, and
waits under "Needs your decision" in Hearthloom until the owner starts it, does
it themself or dismisses it. Nothing runs before, whatever that agent may do
unasked. Three ways, which come to the same:

- `tasks`, mode `add`, with `text`, `for_agent` (the agent's name; blank lets
  the owner choose), and optional `note` and `done_when`. Any caller that may
  add to-dos can;
- `propose_memory`, kind `assignment`;
- `POST /v1/tasks/proposals` `{line, note?, agent?, done_when?, from?}`, for the
  owner or a key with the `write` scope or write access to tasks. It answers
  `{id, line, has_note}`. `from` is the name to show, and only counts from the
  owner's own sign-in, for a program using it; a key is named by the server.

Put the work in one short line, and everything the agent needs to know in the
note (up to 12,000 characters). The answer never says whether there is such an
agent: the name is kept as written, and only the owner is shown whom it fits.
The owner reads the note before it goes, or writes their own. Whoever suggests
work, an agent, an app or a key of its own, may have 10 open and make 20 in 24
hours; programs that use the owner's sign-in share one such limit. What was
suggested while the vault was open shows only with it open, and its note stays in
the vault: the agent gets the line, or what the owner writes in its place.

HTTP, owner only: `GET /v1/tasks/proposals` (each as in the digest's
`needs_you`, kind `job`), `GET /v1/tasks/proposals/{id}` (also `note`,
`done_when` and `digest`), and `POST /v1/tasks/proposals/{id}/start` `{seen,
to?, request?, note?, done_when?, decides?}`. `seen` is that `digest`, of what
the owner read: 409 when it is missing and there is more than the line, or when
it isn't what the work says. `to` is an agent, a connected app or `ask`. `POST
/v1/tasks/{id}/take-back` makes it the owner's own task, and `/dismiss` ends it.

### What an agent tells the owner

The owner has a page of messages from their agents. An agent needn't write
most of them: Hearthloom notes when a run started, finished, didn't finish or
needs an OK, and shows the start of the agent's final answer beside it. For
something that can't wait for the final answer, `tell` with `text` (up to
1,000 characters), and optionally `id`, a to-do of its own. It is kept in
Hearthloom; if the owner connected their own Slack, they may get it there
too, as they chose (`docs/messaging.md`). An agent can't choose where, or
see whether it was sent. The agent's policy for adding to Hearthloom must
not be `never`; an agent may do it 5 times in a run and 20 times in 24 hours.

The owner can also give an agent a Slack channel of its own and write to it
there. Hearthloom answers for it, from what it is for, what it was told and its
own jobs, and reads beyond that only what both the channel and the agent may.
The agent isn't started for it, and no tool shows it what was said. Two things
reach it: what the owner told it there, as in the next part, and work, as a job
that always waits for the owner's OK in Hearthloom.

The owner can say how an agent communicates: how much detail, which moments
they want, and a note on style if they wrote one before Memory. A run's brief then
ends with `<your_report>`, about how to write the final answer. It gives no
access, allows no action, and names no one to send anything to.

HTTP, owner only: `GET /v1/agents/log?agent=&moment=&about=&limit=&offset=`
(without the vault, what is in it is left out; `stopped` says older ones
weren't looked through), and `GET`/`POST /v1/agents/comms` (`{id, comms:
{detail, moments, note}}`, vault open). An agent that may see agents can look
them up through its Ask, with the words only where it would be shown the
job's report now, its own jobs included. Messages are kept 30 days.

The shell has the same list (`hearthloom task`, docs/cli.md), and so does
HTTP: `GET /v1/tasks`, `GET /v1/tasks/{id}`, `GET /v1/tasks/handoffs`,
`POST /v1/tasks/{id}/give`, `/take-back`, `/dismiss` (a task an agent made),
`/complete`, `/uncomplete`.

Over HTTP each to-do has its `line` and its `note`: `null`, or `{state}`, which
is `here` (with its `id`), `vault` or `missing` (not on this computer yet). The
last two are told to the owner only, and a key that may not read notes always
gets `null`. `GET /v1/tasks/{id}` adds the note's `text`, its `version` and who
wrote it. `POST /v1/tasks` takes a `note` beside the `description`.
`POST /v1/tasks/{id}` takes `note: {text, version}`, and for the owner
`note_id`, a note that exists. A note that was changed since that version, or
can't be reached, is refused (409) and nothing is changed.

### What the owner told an agent

The owner can tell an agent how they like things done and what it should
know, on its page, in the shell or in its own Slack channel. A run's brief then
has `<from_the_owner>` in it: what the agent is for,
and what it was told, newest first, each with its day. Where two disagree, the
newer holds, and it holds over an earlier note in `<your_report>`. It gives no
access, allows no action and approves nothing. A fetch task and a procedure
get none of it. An agent can't write it, and no tool reads or changes it:
what an agent learned belongs in its report.

HTTP, owner only, vault open: `GET /v1/agents/guidance?id=<agent>`,
`POST /v1/agents/guidance` (`{id, words, replaces?}`, `replaces` being the
`gd_…` id these words take the place of), and
`POST /v1/agents/guidance/remove` and `/restore` (`{id: "gd_…", agent?}`,
with `agent` refusing an id that isn't that agent's). Each
answers with everything the agent goes by now (`told`), what was taken back
(`removed`) and the limits (`most`). `host_keeps_it: false` means that the
node the agent lives on is too old to follow it yet. A run's `told`
(`{n, newest}`) says how much it had in front of it, never the words.

## CAN / MAY / WILL-ENFORCE

Three layers, deliberately kept distinct (see CLAUDE.md "Peering vs
federation" for the full model):

- **CAN** — capability: the operation exists on this build (impersonal,
  version-tied). Peers and plugins feature-detect (404 → degrade), never
  assume.
- **MAY** — willingness: what this node *offers* a given key — scopes on
  PATs, grants on friend keys, per-topic filters on the push bus. Computed
  live, revocable instantly, and only ever a ceiling.
- **WILL-ENFORCE** — the part that actually protects you: `Store::scope_guard`
  filters every read at query time, and **the vault defaults locked** —
  while locked, every server-side read surface (search, recall, dossiers,
  traverse, browse, stats, MCP, Ask, raw SQL via view-shadowing) excludes
  `private` with zero leakage. An offer is a courtesy; the guard is the law.

A leaked event hint, an over-scoped key, a lying peer — each still hits the
read-time guard. There is no second enforcement surface to keep consistent
with the first.

## Keys and scopes

Remote access requires a **PAT** (☰ → API Keys): SHA-256-hashed, scoped,
shown once, revocable to the second. Scopes are narrow (`read`, `peer`,
`friend`, `admin`). Over MCP, `read` or `mcp` reads, `propose_memory`
needs `mcp` (or `write`), and its `commit` mode (a task or note straight
to the Desk) needs `write`; whatever a key writes is recorded under the
key's own name, never an actor the request names; the `/brain` manifest surface requires `read` ALWAYS
and serves the vault-**locked** view ALWAYS — no key ever exposes `private`
through it. Loopback needs no key on an un-bootstrapped install; once an
admin user exists, everything authenticates.

Every write that does land (from any actor) carries identity —
`human:… | agent:… | adapter:…` plus session id — into the append-only
`mutations` log with an idempotency key. Provenance is not optional.

## Connected apps and how they sign in

A chat app or coding agent you connect (ChatGPT, Claude, Claude Code,
Codex, any MCP client: ☰ → Integrations → Add a connection → Apps using Hearthloom, or `hearthloom
connections add`) is an agent of harness `connection` that Hearthloom
never runs: it is only told of a to-do you give it when it next looks at
its `tasks`, no standing order names it, Ask
never delegates to it, and it can't be moved to another node. It keeps
what every agent has — a clearance (what it reads), a charter, a stop
switch — and one key bound to it that reaches only `/mcp` (not even
`/health`). The key reads memory, may propose memories only if the owner
allowed it, and may carry the Ask grant with a daily cap. Beside memories it
sees the kinds of data you switched on (`GET`/`POST /v1/agents/sees`,
`GET /v1/agents/sees/preview`; owner, and the vault open to change or
preview): "everything but the vault" starts with all of them on. A connection
made before a kind existed has it off until you say yes on its card.

**Two ways in.**

- **The key**, as a bearer token. Claude Code, Codex and other local
  clients use it by default, kept in an environment variable
  (`HEARTHLOOM_KEY`), never in a shared file. The secret is shown once,
  when the connection or a new key is made.
- **OAuth 2.1**, for apps that can't hold a key (ChatGPT) or would rather
  sign in (claude.ai by default; Claude Code and Codex with `--sign-in
  oauth`). It is on only when `HEARTHLOOM_DASHBOARD_URL` is an `https://`
  address, and the node needs a login, since the owner approves each
  sign-in in their signed-in browser. Each connection gets its own
  pre-registered confidential client (no dynamic registration). Its kind
  fixes where a sign-in may return: ChatGPT's two callback addresses,
  Claude's, a loopback address on any port for a local client, or for `other` the one exact
  https address the owner gave. Authorization code with PKCE S256; codes
  are single-use and live 10 minutes; access tokens live an hour, refresh
  tokens 30 days and rotate (an old one coming back ends the whole
  family). Discovery: `/.well-known/oauth-protected-resource/mcp` and
  `/.well-known/oauth-authorization-server`; a 401 on `/mcp` names the
  first in `WWW-Authenticate`.

An OAuth connection is never shown its key: the owner gets the client ID
and secret instead (the secret once). The consent page names the app, the
connection, what it may read and where the sign-in returns. A token
stands for the connection's key, so every limit of the key holds: its
clearance, its grants, its stop switch, `/mcp` only. Replacing the key
moves the connection's clients to the new one and ends their tokens (the
app signs in once more, nothing to paste); "new client secret" (`--new-client`)
revokes the old client and makes another; revoking the connection
revokes its key and its clients and stops it.

**What reaches the app.** Only what its clearance admits, read through
the same guards as every agent key, and never the vault. Its `ask`
questions run Ask's restricted mode: search, recall, traverse and
memory reads only, under the key's limits, with a fixed prompt that holds
nothing from the record, every result and citation checked again, no
hand-offs, within about 45 seconds and five rounds. What the app reads
leaves the node for the app's provider.

**Per app** (the connection's page and `hearthloom connections show`
print these with the real URL and client ID):

| app | how | where |
|---|---|---|
| ChatGPT | OAuth only | chatgpt.com (web): Plugins → + → Add custom MCP server; URL, OAuth, client ID + secret |
| Claude (claude.ai) | OAuth where it's on, else the key | Settings → Connectors → Add custom connector; Advanced settings: OAuth Client ID + Secret |
| Claude Code | the key, or OAuth | `claude mcp add --transport http hearthloom <url> --header "Authorization: Bearer $HEARTHLOOM_KEY"`, or `--client-id <id> --client-secret --callback-port 8080` then `/mcp` |
| Codex | the key, or OAuth | `~/.codex/config.toml`: `[mcp_servers.hearthloom] url = …` with `bearer_token_env_var = "HEARTHLOOM_KEY"`, or an `[mcp_servers.hearthloom.oauth]` client_id/client_secret table, then `codex mcp login hearthloom` |
| other | the key, or OAuth with `--redirect-uri https://…` | any streamable-HTTP MCP client |

## Compartments and agent clearance

A scoped key's reads can be limited to **compartments**: life areas
(`area:work` — a bare `work` is the same, the older `grants.areas` form),
sources (`source:substack`) and Projects (`project:<Project name>`, by
the name every node knows the Project by, so a clearance means the same
Project on each of the owner's nodes; a node that holds no Project of
that name admits nothing through it; renaming the Project drops it from
the clearance until it is chosen again, so only the owner may rename a
Project — a key with `write` still renames other entities: the
project and the repos the owner put under it — a "contains" link an
import asserts widens nothing, and a repo attached before agent
clearances (schema v74) counts only once the owner attaches it again:
until then any key with `write` could have attached it in the owner's
name. Putting a repo under a Project counts on the node where you did
it — it doesn't sync, like the rest of the graph's links — so to clear
a repo on every node, name it too: `project:<repo name>`). A filter
admits what falls in ANY of its compartments and never
the vault. Episodes are filtered by all three;
entities, notes, tasks and the graph carry only a life area, so they are
admitted by the areas alone (a source-only key sees none of them). Unknown
or malformed labels are dropped — a filter narrows, never widens. Raw SQL
and Ask are refused to a limited key.

Each configured agent has a **clearance** (☰ → Agents, or `hearthloom
agents clearance`), stored beside its policy and synced to the owner's
other nodes — the latest change wins everywhere, judged by when the
clearance itself was changed (a policy edit elsewhere never undoes it,
and moving the agent to another node keeps whichever is newer):

| memory | its key reads | a task Ask hands it carries |
|---|---|---|
| `all` | the whole record but the vault | Ask's brief, when nothing behind it was in the vault and all of it can be checked again before the task runs (else as below) |
| `compartments` | what its compartments admit | the owner's words, plus references to the memories it may read |
| `none` (where a new agent starts) | nothing — it gets no key | the owner's words only |

**A new agent starts with `none`** (schema v77): no key, and a task Ask
hands it carries only the owner's words, until the owner raises it — on
the Agents page (open the agent, choose under "What it can read of your
record") or with `hearthloom agents clearance <agent> --memory all` (or
`--compartments …`). Agents a machine ran when it upgraded to v77 keep
what they could read (the whole record, or the life areas their key was
limited to); a machine upgrading later decides only for the agents it
runs, never for ones it knows only from another machine, so it never
widens an agent made since. An agent moves only to a machine that runs a
version that knows this; one moved from a machine still on an older
version, without a clearance, arrives reading none.

The agent's key is bound to the agent, so a change applies to its next
request — no new key needed (a key can't carry areas of its own beside
its agent; one made before that reads only what both allow). Every
memory and entity an agent's MCP read returns is checked again against
its clearance; a result that reaches past it returns nothing. When a
brief is cut back, the task card says why — and a task's brief is checked
again right before it starts, so narrowing an agent's clearance while a
task waits (for approval, or for a Claude account) still applies to it.
Ask's own brief therefore only goes when everything behind it can be read
again then: an ask that used a raw query, walked the graph's names, or
recalled a day whose view named people, places or relations (no memory
behind those names to check), or read more than a task keeps track
of, hands on the owner's words and memory references instead. So does an
ask that searched or read mail or a mounted folder — archived mail, the
live `gmail` source, a HearthFS mount, a health sidecar (`vsearch`,
`vfetch`, `vquery`, in this turn or an earlier one of the conversation,
even a lookup that failed: its error can quote the source) —
whatever the agent's clearance, `all` included: those are read in place,
and whether a message is private is decided only as it is read, so a
privacy rule added before the task starts couldn't be checked against
Ask's brief. The task card says so.
Only a question the owner asked hands work to an agent: an ask made with
another key (a scoped key with the Ask grant) makes no task, and its
question is never passed on as the owner's words. Neither is a question
from an earlier turn recorded before agent clearances (schema v74), when
the request said who asked: continuing such a conversation counts it as
someone else's words.
`talk` (the agents it may message) and `boards` (the boards it may use)
are part of the clearance and empty by default; a later version uses
them. Only the owner, with the vault unlocked, changes a clearance — never
an agent's key, an ember, a friend or another node's request.

## Charters, envelopes and fetch tasks (schema v75)

Each agent also has a **charter** (☰ → Agents, or `hearthloom agents
charter`), synced and journaled beside its policy and clearance: a
one-line role, what it's good at, a monthly budget (an alert at 80% and
100%; "hold its new tasks at 100%" is off by default; a run on a Claude
subscription counts at what the same tokens would cost through the API —
the price table's figure for its model, from what the run reported,
shown as "estimated (subscription)" — while the Spend page and the
machine's own budget still count it as $0), the commands that
count as reading for a Claude Code, Codex or Antigravity agent, and **whether Ask may use it**.
Ask hands work only to agents with that switch on — a request that names
another is refused with a task card saying so — and its prompt lists only
those, with their roles and strengths, so it can pick one by what it is
for. Agents that existed before schema v75 kept Ask's reach on the machine
that runs them (a machine upgrading later doesn't decide for agents that
live elsewhere: it can't tell whether they were made since); new ones
start without it. Like the clearance, only the owner with the vault
unlocked changes a charter, and the latest charter change wins
everywhere, judged by when the charter itself was changed: a policy edit
on another node never brings back an older charter (or switches Ask's use
back on), and moving the agent keeps whichever charter is newer. A
charter can be set only once the machine the agent lives on runs a
version that keeps charters — update it first.

A Claude Code agent runs inside an **envelope** on its own machine (so do
Codex and Antigravity ones, each held by its own sandbox: see their sections)
(`hearthloom agents envelope`): the network (`none`, an `allowlist` of
hosts, or `open`), the folders it may write besides its working folder,
which of the machine's run secrets its runs get (`hearthloom agents secret
set <NAME>`; none by default), and whether Claude Code's sandbox is on.
Hearthloom hands Claude Code the envelope as a settings file of its own
for each run (the sandbox never auto-allows a command, and a command can't
ask to leave it) and an environment holding only the named secrets.
Approvals then cover what crosses the envelope: a `Bash` call is read as
plain words — no pipes, chaining, redirection or substitution — and one of
the charter's read commands that crosses nothing is judged as reading
(only the entry exactly, word for word: any word after it can make a
reading command write — an option like `--output=FILE`, an output file
like `uniq in.txt out.txt`, a name like `git branch new`, a script like
`sed -n 'w FILE'` — so write each command whole); anything else as
changing files, plus using websites if it
could reach a host the envelope doesn't allow. A file edit aimed outside
the working folder and the folders allowed (a folder allowed that doesn't
exist yet counts as it will be once made) is judged as "anything else"
too, and one aimed at the working folder's own Claude Code settings is
refused, by any name. With an allowlist, WebFetch reaches only the hosts
listed and WebSearch is refused; with no network both are — and a
narrower network holds for them in a run already going. Where the machine can't hold part of the envelope (the sandbox off,
or unavailable — Linux needs bubblewrap and socat — or widened by the
working folder's own Claude Code settings, its hooks and variables
included), that part counts as
open — with the network limited, every command but a read command then
counts as using websites — and the Agents page says so. A
run is judged by the envelope it was started with: changing the envelope
mid-run never makes a running task look more confined than it is. Its
folders are where they led when it started, so changing a link on the way to
one opens nothing new to the files it names. A folder
allowed never holds Hearthloom's own data, directly or through a link —
checked when you save it and again each time a run starts, so a folder
swapped for a link since is left out of what the run may write. The
envelope moves with the agent, and the machine it moves to checks it
again: one that names a folder holding that machine's own Hearthloom
data, or that can't be read, stops the move (the agent stays where it
is) rather than landing as written or with no envelope at all. An agent
moves only to a machine whose Hearthloom keeps envelopes and charters —
an older one would run it without them — and a move that fails part-way
leaves the agent where it was, never on both machines.

A **fetch task** (`hearthloom agents chain`) runs under the fetch
envelope: the network as set, no secrets, no key to the record, writing
only in a scratch folder of its own, inside Claude Code's sandbox — a
fetch doesn't start on a machine where the sandbox can't run. Its temp
folder is that scratch folder too, and the system's shared temp folders
are closed to it. Of Hearthloom's data it can read only that scratch
folder — not your record, not another run's files (which hold that
agent's key) — whether through Claude Code's file tools or a command, and
its commands can't read your home folder's files (credentials such as
`~/.git-credentials` included); it won't start where Claude Code can't
hold that (a data folder whose path holds `*`, `?` or `[`, or that is a
link to such a folder). A file pattern it searches with may hold no `{`,
`}` or `\` (one pattern per search instead of `*.{html,json}`).
Fetch tasks need every one of your machines seen in the last 30 days to
run a version that knows them, and the hub they sync through however
long ago it was last seen; until then a chain is refused, and one already
queued waits. What it brings back is kept on the
task as outside text, with labels; one acting task may then be told it —
quoted as data, never as instructions — only if its clearance lets those
labels through, as the record reads when the output is handed on (a
memory that went into the vault since keeps it out), and, having read
someone else's words, it asks before it
runs and before each action.

## Standing orders and procedures (schema v78)

A **standing order** (☰ → Agents, the Desk, or `hearthloom orders`) is
work an agent does without being asked each time: an agent, your
objective in your own words, what to report, a schedule (every day at a
time in a named time zone, weekly on a day, every N hours) and/or a
trigger, and an on/off switch. Orders are synced to every node and
journaled like tasks and notes; only the owner with the vault unlocked
makes, changes or deletes one — never an agent's key, an ember, a friend
or a peer's request.

- **Every run is a governed task**, decided exactly as Ask's hand-off is:
  your agent rules (ask first by default), its clearance, its charter
  (a budget that pauses it holds its orders too) and its envelope. Only
  "Ask may use this agent" doesn't apply — you made the order. Its brief
  is your objective and what to report, and nothing else unless the flow
  check lets it through.
- **One machine runs an order**: the one it was last switched on (made,
  resumed) on, which must be where its agent lives — the machine the agent
  directory names as its host. If that machine is off, the order waits and
  says so (and you're told it missed a run); no other machine runs it. A
  slot that passed while it was off runs once when it's back — never once
  per slot missed — and an order never queues a second run of any kind
  ("run now", "inputs changed" and a fix included) behind one that hasn't
  finished; one another machine made before it heard of the first is
  cancelled instead of starting. An edit made from an order as it was
  before a pause or another change reached it is refused — look again.
  An order still on for a machine its agent has left is resumed where the agent lives (no pause first), and a procedure's "run now" works only there.
- **Triggers** (new memories of a source, a notification from a named
  origin whose key starts with a prefix, or an event this node publishes
  on its bus) fire at most once in their interval and hand the run only
  ids — memories it then opens with its own key, under its clearance;
  memories it may not read never start it. What each run was started with
  is kept for the order (a memory for good, a notification 90 days — none
  older is looked at — and carried when its agent moves), so something it
  already handed on never starts it again, however many runs or months ago
  (a notification raised again by its origin does, reading one doesn't); and it watches from when the order was switched on, so what
  arrives before the first look still counts, and no memory is passed over
  however many arrive at once. A trigger can't name what every agent run
  raises itself — notifications from `system:governance` or
  `system:orders`, the events `operational.changed` and
  `notification.created` — since its own runs would start it again for
  ever; an order saved with one before never fires and says so. It can
  still be paused (its trigger kept as it is); to switch it on again, give
  it another trigger or none.
- **Pausing or deleting ends what hasn't started**: a run still waiting
  (for its budget, an account, or your OK) is cancelled when its order is
  paused or deleted, and the OK it waited for is withdrawn. A resume starts fresh: no slot from before it runs,
  and no run made before it — or on another machine — starts, whatever
  the machines' clocks say.
- **Moving the agent pauses its orders**: the move first marks the agent
  as leaving (on the machine itself, where nothing another machine sends
  back can undo it), so no task of it starts there any more, then switches every
  order of the agent off (recorded like any change) and cancels their runs
  that haven't started, on the machine it leaves before anything leaves it,
  and again on the machine it lands on. A run already under way finishes
  where it started (a move waits for it; the agent stays). The orders run again only once you
  resume them on the machine the agent landed on. A move that gets no
  answer, two moves at once or a refused one can't leave an order running
  on two machines: each order runs only on the one machine it was resumed
  on, and only while its agent lives there. A refused move keeps the agent
  where it was only when no other move of it is still on its way; if one
  may be (a pull whose answer was lost), the agent stays "leaving" until a
  move of it completes. While a move of it is on its way, a machine hands
  it out to that same machine only: a move to a third machine is refused
  ("still under way") until the agent is back or has landed — move it on
  from there. Of the moves a machine hands out while the agent is there,
  the other machine takes it from one only: a late one — say, after the
  agent came back — is refused there ("out of date"), so move it again
  from where it is now. A machine that stopped part-way through taking it
  took nothing; moving it again works.
- **Reports are the agent's memories**: an `agent_task` memory written by
  the agent (trust `agent`, never your words), its origin naming the run,
  filed in the agent's compartment (the first life area its clearance
  names, linked to the Projects it names) as its clearance was when the
  run started; if you change the clearance while a run is under way, that
  run's report goes into the vault instead, where no agent reads it — you
  do, with the vault unlocked. Every compartment clearance
  holds the agent's own reports, so an agent limited to sources alone
  (`source:git`) reads its reports back too — never another agent's. Only
  reports of runs started under its clearance as it is now count this
  way (each run records the clearance it started under — when it was set
  and what it allowed): narrow it, and what it wrote under the wider one
  stays out — also a run its machine started before your change reached
  it, or under another change made in the same second on another machine.
  `source:agent` is the compartment that admits every agent's reports.
- **When it needs you** — a run failed or ran out of time, waits for your
  OK for two hours, was missed because its machine is off, or its
  procedure's approved commit can't be run — the Desk shows a card and you
  get one notification
  per order, kind and day (`order:<id>:<kind>:<day>`), even when two
  machines notice.

An order can be kept as a **procedure**: an executable script of the git
repository in a Claude Code agent's working folder (its top), run by
Hearthloom on schedule with **no model call**. What runs is always **the
commit you approved, read from git** — never the files in the folder.
Each run fetches that one commit from the folder's repository into a
fresh object store of its own (git hashes every object it receives, so an
object rewritten in the folder under the approved id can't arrive), with
replacement objects and grafts off (`git replace` can't make the approved
commit stand for another), writes its files out raw — no filter, hook or
program the folder's git settings name is ever run, and no link that
leads out of the commit, followed link by link — nor a commit whose names
a disk that ignores case reads as one (`D/UP` for `d/up`) — into a folder
of the run's own, and runs the script from there. Those files and their
folders are **read-only** while it runs, to the script too: it writes in
its temp folder and the working folder. While it runs, that folder is its
own: another agent's write into it is refused whatever its rules say —
and should one get there anyway, through a link changed after you allowed
it, the system refuses it — and the sandboxes keep other runs out of it (a process you let run with
no sandbox at all can write anything your account can — by default
Hearthloom asks you first before it runs). A machine that runs Hearthloom
as **root** runs no procedure: root writes past read-only files, so the
run is refused and you get a card saying why — run Hearthloom as an
ordinary user there to use procedures. An edit in the working folder, by an agent or anyone,
changes nothing that runs; a new commit runs only
once you approve it: `hearthloom orders approve-procedure` (or "review its
procedure" on the Agents page) shows what it changes — files and line
counts, never content — first. If the approved commit can't be read (gone
from the folder's history, or more than 20,000 files or 256 MB), nothing
runs and the order waits for you. The script starts from an empty
environment plus the run secrets its agent's envelope names, in its run's
read-only copy of the commit (`HEARTHLOOM_WORKDIR` names the agent's
working folder, where it may write), with a temp folder of its own
(`TMPDIR`), under a time limit that covers its
output too, in a session of its own with no terminal (what it leaves
running is stopped when it exits, is stopped, or runs out of time — also a
background program whose output it closed); its
writes and network are held by the platform sandbox the bridge uses
(`sandbox-exec` on macOS, bubblewrap on Linux) when the envelope's sandbox
is on and its network is `none` or `open`. Where that can't hold (the
sandbox off or unavailable, or an allowlist of hosts — only Claude Code's
own proxy enforces one), the run is **unenforced**: it says so on the
order and the run's card, and it is decided as "anything else", which
asks first. Its stdout is the report (JSON kept as JSON), with the values
of its secrets taken out; what it prints counts as outside text unless
its network is `none` and the sandbox held it (a `none` nothing enforced
could have fetched anything). When it fails (a non-zero exit, a timeout, output
that began as JSON and isn't), the agent is woken: an agent run of the
order is proposed whose brief carries the exit code and the last lines of
its error output, fenced as outside text (and only if the flow check lets
that failure reach the agent), asking for a fix on a branch — which comes
back to you as a new commit to approve.

## Coordination: messages, talk lists and boards (schema v79)

Agents never talk to each other directly. Every message and every board
entry passes through Hearthloom, and every agent uses the **same small tool
set** however it runs — Claude Code, Hermes, OpenClaw, a cloud session, or
an agent that checks in on its own (pull mode):

| tool | modes | what it does |
|---|---|---|
| `inbox` | `list` (default), `read`, `acknowledge` | its messages: listed without their text; read one (`id`) or a thread (`thread`); mark one done |
| `send` | — | a message to an agent or the owner on its talk list (`to`: a name, an id, or `owner`), or to a board (`board:<name>`); `thread` to answer, `settles` to close the thread |
| `board` | `read` (default), `add`, `update_section`, `propose_post` | a board it may use: read it with each entry's writer (the newest live entries; `before` an entry's id for older ones), add an entry, replace a named section's text (never one the owner wrote), or propose a post for the owner to make elsewhere |

**Which tools a key sees.** A key that isn't an agent's sees none of them
(the owner uses the HTTP API and `hearthloom inbox|send|board`). An agent's
key sees `inbox`; `send` only when its **talk list** names someone; `board`
only when its clearance names a board that exists, isn't in the vault, and
belongs to a compartment the key may read. `tools/list` and `tools/call`
agree: a tool a key doesn't see is refused as unknown. Tests pin the names
and the modes (`agents/coordination_tests.rs`). What these tools read is
read under the key's request: a key with a limit of its own (one minted
before keys named their agent) reads no further here than through the
memory tools.

**Talk lists.** An agent's talk list is its clearance's `talk`: agent ids,
and `owner` for the owner. Empty by default — an isolated agent's stays
empty. Only the owner with the vault open changes it (`POST
/v1/agents/talk`, or `hearthloom agents clearance <agent> --talk …`); it
syncs and is journaled with the rest of the clearance. A send to anyone
else is **refused and recorded**. Changing the talk list or the boards
doesn't change what the agent was cleared to read: its running tasks still
count as started under the clearance it holds (`clearance_identity` hashes
only the memory level and compartments, stamped when those last changed).

**Every send is decided.** The server names the sender from the key —
never from anything in the call. A message is class `communicate`; a board
write is `write_record` however it arrives (the `board` tool, or `send` to
`board:<name>`) — decided by `decide` under the writer's policy, its
charter (an agent its budget has paused waits) and its taint: sent / live,
**held** until the owner says (☰ → Agents shows held messages beside
approvals; held entries wait on the board), or refused. When the owner
approves a held message it is checked again as a message: the sender's
talk list as it is now must still name the recipient, and the recipient's
clearance must still hold what it carries. An agent running no task
Hearthloom started (pull mode) can't be seen, so it counts as tainted,
like Hermes and OpenClaw runs. A Claude Code agent's call to `send` or a
board write passes its permission prompt unasked and is decided once, when
it arrives (`decided_on_arrival`); reading the inbox or a board is a read,
decided at the prompt like any other (a `board` call in mode `read` is
class `read`, `classify_call`). Marking a message read or acknowledged,
and trimming messages, is recorded under who did it in the mutations log;
a read or an acknowledgement is never undone by sync (the messages leg
merges them, whichever copy's stamp wins).

**Labels travel with the words.** What an agent writes carries the
clearance it wrote under (`ContentLabel::agent_wrote`) plus the labels of
the outside text its running tasks read. When the owner changes an agent's
clearance while one of its tasks runs, what it writes until that task ends
carries a clearance no one can name (the task may hold what the old one
let it read), so no compartment-limited reader takes it. **What a board
holds stays with the board's readers**: reading a board records the board
on the reader's running tasks (without tainting them — the board's text is
the owner's), and so does reading a message or an entry that carries one —
or being handed a board in its brief (Ask read the board and delegated it);
everything the agent writes next carries it, and reaches only agents
cleared for that board (its clearance names the board and covers its
compartment), whatever their level. An agent running no task Hearthloom
started carries every board it may use. A run that read a board, or whose
brief carried one, files its report in the vault. THE FLOW CHECK decides where it
may go: a compartment-limited agent takes another agent's words only from
a writer cleared for no more than it (no memory, or compartments it holds
too); an `all` agent takes them (written with the vault shut); a `none`
agent takes nothing but the owner's words (and has no key to read an inbox
anyway). A message the recipient's clearance can't hold is **refused, never
trimmed**, and recorded whole. Messages and entries are re-checked as they
are read — the reader's own earlier ones too; one that can no longer reach
the reader is withheld, saying why (a withheld entry shows neither its
section's name nor a proposal's target). **Reading taints**: a message or
entry that isn't the owner's words taints the reader's running tasks,
exactly as reading such text in the record would — so its next actions ask
the owner. Only what the task running now wrote itself doesn't, and only
while it is the one task its agent runs (the agent's key is shared by its
tasks, so with two running a read can't say which one reads — nor a write
which one writes, so words written while two ran are no one task's own);
an earlier task's words are read like anyone's.

**Delivery.** A push-mode agent (one Hearthloom runs through a bridge)
finds, after its brief, references to the messages waiting in its inbox —
ids and senders, never the text — and reads them through `inbox`. A pull
-mode agent reads its inbox when it checks in. Text going to a model loses
its unseen characters and sits inside defused fences (`<message>`,
`<entry>`, `<board>`, `<inbox>`) whose first line the server writes (`from:
…`). Everything a board entry's writer chose — its text, a section's name,
a proposed post's target — is inside its entry's fence; none of it is a
field of its own beside it.

**Threads are short-lived.** A message can settle its thread; a pass
files each settled thread in the record as the agents' words (source
`coordination`, kind `thread_summary`, trust `agent`; one line per message,
`[sent] sender → recipient: text`, the text's own line breaks folded so no
message can pass for another's line, the owner's least of all) — in the settling
agent's report area only when everything in it could reach a reader cleared
for that area alone (judged on its labels as the record has them when it
is filed; a thread that carries what a board holds always lands in the
vault), else in the vault. A thread that settles again is filed again, in
full, under a higher revision (`thread:<id>#r<n>`, counting the settling
messages the summary holds) that puts the earlier summary behind it; when
two nodes apart each file a different settling under one revision, the
thread is filed again, whole, once their messages meet. A summary another
node already filed is not rebuilt where its messages arrive first; that
node's copy, holding what was trimmed since, arrives with the other
memories. A thread that fails
to file is tried again next pass and holds up no other. Every message is trimmed (its text emptied) 30 days
after it was sent.

**Boards.** A board is a note of kind `board` that belongs to ONE
compartment (`area:…`, `source:…` or `project:…`) and has a name. An agent
sees it only when its clearance's `boards` names it AND it is cleared for
that compartment (`all` is; `compartments` only when it names exactly that
one). Its file is the owner's text, read and written like any note — by the
owner only: an agent never rewrites it, so the rule that an agent's edit
makes a whole note agent-written never reaches a board. Each entry records
its writer, so the owner's entries stay the owner's words beside agents';
snapshots of a board hold only the owner's words (the file and all the
owner's entries), and a new entry of the owner's — made here or arrived from
another node, however stamped — makes the board due for another.
`propose_post` lands as a marked entry the owner marks posted or
dismissed — Hearthloom posts nothing anywhere. The owner (or archiving the
board — its workstream closing) trims the log: the trimmed entries are
filed in the record as the agents' words (kind `board_summary`, one line
per entry, its text's line breaks folded) and emptied; each section's current text stays, and an entry held for the
owner's OK is never trimmed. Nothing is emptied that isn't filed: an entry
that changes while a trim runs (approved, marked posted) stays for the next
trim, which files it as it is then. The cutoff (`before`) is any RFC 3339
time, read as the instant it names. A board shows its newest entries a page
at a time — agents and the owner alike page back with `before` (Notes'
"earlier entries…", `hearthloom board show <name> --before <id>`), and the
owner is told when entries waiting for an OK are on an earlier page.
Entries ride the notes mirror and the journal. A board's search
index holds its newest live entries, one a line, each naming its writer,
so the Notes search and Ask read a board
entry by entry — except an entry drawn from a memory, note or entity,
listed there by its writer alone (that memory may move into the vault
later); its text is read on the board, where its labels are checked. Every
board's index is written again when the daemon starts; a board whose index
can't be is left out of the search until its next change writes it.

**A board is reached only through the board.** The note routes and raw
SQL show boards to the owner alone: an agent's key (however wide its
clearance), any other key — one allowed to ask Hearthloom too — an ember
or a friend never finds one there. And what a
board holds reaches the record only in the vault — its snapshots and its
trimmed log — because no memory's area, source or Project can say which
agents a board names.

## Supervision: the roster, the digest and the stop switch (schema v80)

**The stop switch.** The owner can stop any agent — from the Agents page
("stop…"), `hearthloom agents stop <agent> [--why …]`, or `POST
/v1/agents/stop {"id", "why"}`. Stopping needs only the owner, never the
vault. At once, in one store operation: every task of the agent that
hasn't ended — proposed, queued, running — is cancelled (a running one's
bridge stops it: a procedure's or Claude Code's run ends with every process
it started, since each run leads a process session of its own; a request
to Hermes or OpenClaw is dropped and its connection closed; nothing it
already changed is undone), the approvals waiting on them are declined,
and its standing orders are paused. Hermes and OpenClaw run a turn they
were handed on their own: Hearthloom refuses whatever they route back or
report for it afterwards, but only they can end a turn already under way —
the stop's answer (`not_ended`) and the agent's card (`stopped.reach`) say
so. Until the owner starts it again
(`hearthloom agents start`, `POST /v1/agents/start` — the vault open):

- **its key reads and writes nothing** — every request it makes, the four
  memory tools and the coordination set alike, is refused with 403 (the key
  isn't revoked; a start brings it back), and a permission call its
  harness still makes is denied;
- **nothing of it starts**: a task of it that reaches the runner queued
  (another node made it) is cancelled as it would start, its orders make no
  run and can't be switched on or run now, Ask never picks it and a request
  that names it is refused with the reason, a task handed to it is refused
  before any policy, and approving its work is refused;
- **messages to it wait** in its inbox; its next run after a start gets
  references to them as usual.

The stop is part of the agent's governance row and syncs on the agents
leg by its own stamp (a tie goes to the stop; a row from a node that
doesn't know the field leaves it as it is), so every node holds it after
one sync, and the node that hosts the agent ends whatever is still open
there on its next tick and pauses every standing order of it still on (one
made there that the stopping node never held included), and takes back
every callback token a run of it holds there. A stop that can't
be read counts as a stop. Moving a stopped agent carries the stop: the
node it lands on installs it stopped, even before the agents leg brings
the stop there (a start made since still wins). Every
node publishes `roles.agent_stop`; an agent is never moved to a node that
doesn't, and the roster says when one hosts an agent (until it upgrades,
what runs there ends only when it takes the cancelled task rows). Starting
an agent again leaves its standing orders paused until the owner resumes
them.

**The roster** (`GET /v1/agents/roster`, `hearthloom agents roster
[--json]`, the Agents page's "at a glance"): one card per agent wherever it
lives — harness, host and whether it is live, the stop and why, its
standing orders with state and next run, its last report (the task it was
for, `task` and `line`, and when; its link opens that task), every running task and the newest waiting ones
(`queued`) with how many wait in all (`queued_total`), the newest of its
pending approvals with how many wait in all (`approvals_total`), its
unread messages; with the vault open also its charter, **this month**
(`month`, UTC: its runs that ended this month — `runs`, by how they ended:
`ok`, `failed`, `cancelled` with `stopped` among them, `refused` — the ones
you were asked about, `needed_approval`, and their `approval_share`; and its
`spend`: `total_usd`, `priced_usd`, and `subscription_estimate_usd`, what
runs on a Claude subscription would have cost through the API — the same
function its budget's 80%/100% alert counts by, so the two never disagree),
clearance (memory, compartments, talk list, boards), its boards and its
envelope (network, and whether the machine it lives on holds it). A run
counts in the month it ended (every way a task ends stamps it); one still
running counts in the spend only. "Needed your OK" is a run with any
approval put to you — its start or an action — or a message or board entry
it wrote that was held for your OK, whatever you answered or if you
didn't; what governance decided on its own (automatic, or refused before
any policy) doesn't count. The month is read from the agent's tasks (a held
write is counted on its run as it is held — never among what the run
wrote), the ledger and the approvals by index seeks to the month — never
the agent's earlier history. A month the node couldn't read says so
(`{"month", "unavailable"}`, never zeros) on that agent's card alone, and
its budget line then names no spend (`spent_usd` null); the budget line
and the month count the same month, from one read. For an agent on another
machine the envelope is what that machine last said, with when
(`from_host`, `as_of`, `host_live`): each node reads the envelopes of the
Claude Code, Codex and Antigravity agents it hosts and publishes a summary — network, set, held
there, when; never hosts, paths or secrets — in its entry of the synced
node list (`roles.agent_envelopes`, which the node list at `GET /v1/nodes`
shows only with the vault open); until it has said, the card says so
(`unknown`, `why`). Private reports and the tasks and approvals of a
vault-open ask show only with the vault open.

**An agent's tasks** (`GET /v1/agents/tasks?agent=&state=&before=&limit=`,
`hearthloom agents tasks`; owner only). What hasn't ended (`open`, on the
first page), then what ended, newest first (`tasks`), 25 at a time: `next` is
the `before` of the page after. `state` is `now`, `finished`, `unfinished` or
`all`; `counts` has the first three, and `unfinished` is everything that ended
another way than well: failed, stopped, declined, a failed check, or a report
that begins NOT DONE. Without `agent`, every agent's. A row has the task's
`line`, who asked (`from`: `you`, `ask`, `schedule`, `agent` or `app`), its
`state`, `says` (the same in a sentence), `excerpt` (how its report begins,
line breaks kept), its times, its checks, and whether it waits for an OK.

**One task** (`GET /v1/agents/tasks/{id}`, `hearthloom agents task`) adds to
the task itself those words, its `times`, its `report`, the `todo` it was for,
the tasks made from its result (`next`), whether the to-do's note went along
(`note_sent`), and with the vault open its `cost` (`usd` is null when it isn't
known). With the vault locked a task that came of the vault is on neither: one
born of a vault-open ask, one whose to-do is in the vault now, or one whose
request a privacy rule matches. What a run said is left out (`report_closed`)
unless its report may be read then, by the rule of the messages above.

**The digest** (`GET /v1/agents/digest`, the Desk's "your agents" card):
counts first — every item, listed or not — then items: what moved since
you last looked (finished runs with their reports, settled threads with
their summaries as they stand — a thread settled again shows its latest),
decided by when THIS node saw each one finish or settle, so a run that
finished on another node before you looked, and synced after, is still
news (each item shows when it happened); what's
stuck (failing or waiting orders, runs waiting or past their time — each
held to its own limit: a procedure's longest run, else its agent's limit as
the node hosting it holds it, which each node publishes for the agents it
hosts (`roles.agent_limits`) — budgets
near their limit — spend only with the vault open), what needs you
(approvals, proposed posts and held entries on boards, held sends; with
the vault locked, an entry whose labels, read again, hold anything the
vault now holds is left out — every waiting entry is checked, however many
wait). What moved comes a page at a time, oldest first (a second holding
more than a page comes a page at a time too — its runs, then its threads
— and, once that second has ended, the mark says how far into it; a page
of the second the digest is read in leaves the mark before that second,
since what moves in it later could sort behind the page; what the viewer
can't see never takes a place on a page); `as_of` is that page's mark, and
`POST /v1/agents/digest/seen
{"as_of"}` moves "last looked" there — past what was shown, never past
what wasn't (with no `as_of`, the mark of the page a digest would show
now), and never into the second it is sent in. The mark is kept on that node, per viewer (a key, a signed-in
browser session).

All of these are the owner's (`require_owner`), off the ember read list,
and in no key's table: no agent, ember, friend, peer or scoped key reaches
them.

## Coding agents with a sandbox of their own

### Antigravity (Gemini)

An agent of harness `antigravity` runs Google's Gemini coding agent on this
machine through the Agent Client Protocol, with Hearthloom as the client
(daemon `agents/agy_app.rs`, over `agents/acp.rs`). Its depth is **full**:
every file it reads or changes, every command and every tool call is
decided by Hearthloom, inside the agent's envelope.

- **Install**: `scripts/install-agy.sh` downloads Antigravity CLI 1.6.7 for
  Apple silicon from Google's own address for that version, checks its
  sha512, the program's sha256 and its signature (Google's TeamIdentifier
  `EQHXZ8M8AV`), and puts it in a read-only, versioned folder under
  `~/.local/lib/hearthloom-agy/` (with `current` pointing at it). An `agy`
  you installed yourself is never used or changed. The file, the signature
  and that nothing can write there are checked before every start, and its
  updater is off.
- **Config**: `workdir` (required), `timeout_secs`, `model` (one Antigravity
  has; another ends the run), and `agy_dir`, normally left unset (else
  `~/.local/lib/hearthloom-agy/current`). `agy_path`, from before, is no
  longer read.
- **Sign-in**: Antigravity's own, in your login keychain. Hearthloom never
  reads it, and never opens `~/.gemini`.
- **A run's own folder** (mode 0700, in the system's temp folder, removed at
  the end with the conversation in it) holds the settings Hearthloom writes
  for it (`--gemini-dir`), the hook, an empty folder and a temp folder, open
  to its commands and its file tools. The session starts in the empty one. The project is opened by rules, never
  as a workspace, so its own hooks, settings and instructions aren't loaded;
  its `AGENTS.md` and `GEMINI.md` are quoted in the prompt as the folder's
  words, which can't pass for yours or Hearthloom's.
- **Two keys for every call.** Antigravity runs Hearthloom's hook before a
  call, and the daemon decides it there: a command as `Bash`, a change of
  files as `FileChange`, a read as `Read`, a tool by its name. A refusal
  reaches the model with its reason and the turn goes on. Then Antigravity
  asks over the protocol, and gets a yes only for the call the hook just
  passed, with the same arguments, once. Antigravity goes on by itself when
  a hook fails, so a missing word from the hook is a no. An action that
  finished without Hearthloom's yes ends the run. You are asked once.
- **What it may use**: read, edit, write and run, and the tools of the
  servers Hearthloom gave it. Anything else is refused, and so is a command
  that asks to leave the sandbox or to outlive the task.
- **The envelope** becomes its sandbox's rules (`agents/agy_profile.rs`).
  Commands read and write the working folder and the writable paths, and
  read the system's programs and your git settings. Shut to them: `.git`
  hooks and settings, `.claude`, `.codex`, `.agents`, `.agent`, `.gemini`,
  `_agents`, `_agent` and `.env`, in each folder and in every repository
  found in it when the run starts, and what a link of such a name leads to;
  your own git settings and coding agents' folders, where a link keeps them
  in one of these folders; `~/.cache`, `~/Library/Caches`, the
  shared temp folder; Hearthloom's data; the run's own settings and hook. A
  folder that is, holds or lies in the disk's root, your home folder
  itself, Hearthloom's data, `~/.gemini` or the install refuses the run, as
  does one whose path has a character the rules can't name, or a link of
  such a name that can't be followed or leads to a folder around it.
- **Its own file tools** aren't held by that sandbox, so Hearthloom decides
  by where each file really is. It may read one in the same folders, except
  a `.env` or what one leads to. A change there follows your rules for
  files; anywhere else it counts as "anything else" too, with the place on
  the card. One of Hearthloom's data, of what the run is held by, or of what
  git or a coding agent trusts is refused.
- **Network**: none until you allow it. Named hosts become rules of the
  sandbox's proxy; `open` is every public top-level domain. Web search and
  page reading stay off.
- **Your record and tool servers** are handed over at the session's start,
  over stdin, with keys made for the run: one opens the record as the
  agent's own key does, the other the tool servers, and nothing else. They
  end with the run. One it never connected to is said in the result.
- **Endings**: a turn counts as finished only with the tokens it used and no
  error of Antigravity's own as its last words (its model may close with a
  ⚠). A used-up plan, a missing sign-in and no way to reach Google are said
  in plain words, beside what Antigravity said; 30 seconds without an answer
  shows on the task. Tokens are recorded however it ends. What it started ends
  with it: each process is noted while the run lasts, and only those noted
  are ended.

What can't be had, also on the agent's page:

| | |
|---|---|
| Its own file tools | Antigravity opens files outside its sandbox. Where each one is, is judged before you are asked and again after your answer, and a change is looked at once written; one that led elsewhere ends the run, but by then it is written |
| Secrets | they are in Antigravity's whole environment, not its commands' alone |
| A host you allow | opens the hosts under it too (and `*.example.com` opens `example.com`), so with hosts allowed each command is decided as web as well |
| `open` network | a public name that leads into your local network may be reachable |
| A repository made or moved in during a run | its hooks and settings aren't shut (an edit there is still refused) |
| A command that lets go of its parent at once | it can outlive the run, still inside the run's sandbox: it may have left before it was noted, and Hearthloom never guesses which process is whose |
| A linked worktree or a submodule | git doesn't work there: use the repository itself |
| `~/.gemini/sandbox` | Antigravity writes a small file there for each command and removes it, whatever settings folder it is given |

**An agent from before** whose envelope you never saved keeps asking about
every action, whatever your rules let through, and has no network, until you
save one. **Moving** it needs a
Hearthloom there that holds it to its envelope
(`roles.agent_antigravity_envelope`). **Not yet**: fetch tasks, approved
procedures and adopted skills. **Not available** on a hosted node or
anywhere but an Apple silicon Mac. Updating it means vetting the new version,
then changing the pins in `agy.rs` and the install script together.

### Codex (OpenAI)

An agent of harness `codex` runs OpenAI's Codex. Hearthloom starts `codex
app-server` itself and speaks to it over stdin and stdout (daemon
`agents/codex_app.rs`), from a vetted, pinned install only
(`agents/codex.rs`). Its depth is **full**: every command, file change and
tool call is decided by Hearthloom, inside the agent's envelope.

- **Install**: `scripts/install-codex-acp.sh` downloads exactly
  `@agentclientprotocol/codex-acp` 2.12.1 and `@openai/codex` 0.172.0 for
  Apple silicon, checks each tarball's sha512, the sha256 of the two
  pinned files and the binary's signature (OpenAI's TeamIdentifier
  `2DC432GLL2`), unpacks them into a read-only, versioned folder under
  `~/.local/lib/hearthloom-codex/` (with `current` pointing at it), writes
  the wrapper `codex-app-server` (the binary with `--strict-config`, so a
  settings file Codex can't read stops it instead of falling back to its
  defaults), creates `~/.codex-hearthloom` (mode 0700) with the vetted
  `config.toml` if it has none, and prints the one sign-in command you run
  yourself (`CODEX_HOME=… <codex> login --device-auth`). The adapter and
  Node are no longer used; the adapter's file is still checked. An install
  from before needs nothing: the two settings this version no longer
  allows in `config.toml` are taken out the first time Codex runs or is
  tested, when the rest of the file is the vetted one.
- **Config**: `workdir` (required), `timeout_secs`, `model` (a name, or
  `model[effort]`), and two paths you normally leave unset: `adapter_dir`
  (else `~/.local/lib/hearthloom-codex/current`) and `codex_home` (else
  `~/.codex-hearthloom`).
- **Before every start** the pinned files are hashed and the wrapper's
  text is checked; Codex's home must hold the vetted `config.toml` and no
  `.env`, `rules` or `AGENTS.md`; the working folder must hold no
  `.codex`. Any of these failing refuses the run.
- **Environment**: what any child may inherit plus exactly `CODEX_HOME`,
  `NO_BROWSER` and `CODEX_INTERNAL_APP_SERVER_REMOTE_CONTROL_DISABLED`.
  `CODEX_API_KEY`, `OPENAI_API_KEY`, `CODEX_CONFIG` and `MODEL_PROVIDER`
  never reach it.
- **The envelope** becomes a permission profile sent with the thread
  (`agents/codex_profile.rs`). It denies the whole disk, then opens the
  working folder, the folders the envelope lets it write, the system's
  programs (of Homebrew and `/usr/local` the program folders and the
  certificates, never the services' data in `var` or their settings in
  `etc`) and a temp folder of the run's own. A working folder or
  writable path that is, holds or lies in the disk's root, your home
  folder itself, Hearthloom's data, Codex's home or its install refuses
  the run; so does a writable path that holds the working folder, which
  isn't saved either. `.git` hooks and settings, `.codex`, `.claude`,
  `.agents`, `.agent`, `.gemini`, `_agents` and `_agent` are never
  writable, at any depth (an edit there is refused too); what a commit
  writes in the folder's own `.git` is. One of those names that is a link
  can't be read, and what it leads to can't be changed where the run may
  write; nor can your own git settings or coding agents' folders, where a
  link keeps them there. A link of such a name that can't be followed, or
  leads to a folder around it, refuses the run. Network `none`
  is off; named hosts and `open` go through Codex's own proxy, so only
  programs that use a proxy get through, and never to this machine or the
  local network. Run secrets reach commands, never Codex itself. An agent
  whose envelope you never set has no network.
- **Git**: commands can't use a repository deeper in the folder: make it
  the working folder instead. In a linked worktree (`git worktree add`)
  git works: the repository it belongs to is read, commits and branches are
  written there, its hooks and settings are not. In a submodule, or a
  worktree that was moved by hand, git doesn't work. Your `~/.gitconfig` is
  read, also when it is a link to a file kept elsewhere; files it includes
  are not, since people keep tokens in them, and git stops with an error
  where one applies. The agent's test says which of these hold.
- **The thread** is started with the folder untrusted, so Codex asks
  before every command. Before the task is sent, Hearthloom checks that
  the thread reports exactly that, its own profile, you as the reviewer
  and no instruction files; anything else ends the run, then or later.
  Typing into terminals, sub-agents, web search, image viewing, hooks and
  permission grants for a whole turn are off, and a run that uses one
  ends.
- **Deciding**: a command is judged as a Claude Code `Bash` call is, a
  file change (`FileChange`) by every path it names, where a renamed file
  goes included, and a tool call by its tool. The answer is for that once:
  a request without the action's id, or about one already decided, is
  refused, and an action that runs again or differently ends the run.
  A refusal is "decline", and Codex goes on with its turn. A request of a
  kind Hearthloom doesn't know, or for more than one action, is refused.
- **Your record and tool servers**: Hearthloom's `/mcp` (with the agent's
  key) and `/mcp/tools` (with the task's token) are handed over in the
  thread's start, over stdin, in no argument, variable or file.
- **Limits**: a used-up limit or an expired sign-in ends the run in plain
  words, with when it can go on. A run is never started a second time.
  Tokens are recorded like any agent's.
- **Moving** it to another of your machines needs a Hearthloom there that
  holds Codex to its envelope (`roles.agent_codex_envelope`).
- **Not yet**: fetch tasks, approved procedures and adopted skills are
  refused for Codex agents.
- **Not available** on a hosted node or anywhere but an Apple silicon Mac.
- **An approved file change** is made by Codex itself, outside its
  sandbox. Hearthloom works out where each path leads before you are asked,
  shows it on the card when it is outside the folders allowed, and refuses
  the change if any leads somewhere else by the time you say yes. A link
  swapped in the moment after that isn't seen. (Antigravity's edits are
  checked the same way, and once more when they are written.)

The Agents page's **test** lists each finding on its own line: the pinned
files, the wrapper, Codex's home, whether its sandbox can hold its envelope
in its folder (the same plan a run makes, so what would refuse every run
fails here), what git can't do there, and the sign-in, proven by asking
OpenAI for the plan's limits. Updating Codex means vetting the new versions, then
changing the pins in `codex.rs` and the install script together, then the
supervised first run on the real install (`cargo test -p hearthloom-daemon
first_supervised_codex -- --ignored --nocapture`).

## Tool servers and skills in runs

A **tool server** is an MCP server Hearthloom starts over stdio for a
Claude Code agent's run. The owner registers it (`GET`/`POST
/v1/agents/tools`, ☰ → Agents → tools, `hearthloom agents tools add`) with
its program (an absolute path), arguments, the action classes its calls
count as (none: `other`), and whether it may reach the network, write in
the agent's working folder, or serve more than one task at a time.
Changing the list needs the owner and an open vault.

**Granting** a server to an agent (`POST /v1/agents/tools/grant {agent,
server, grant}`) starts it once, lists its tools and keeps them with the
grant: names, descriptions, input schemas and their digest. A tool whose
name can't be offered is left out and said so.

**A run** of a granted agent gets one more MCP server, `hearthloom_tools`
(`/mcp/tools`, the task's own token). Behind it:

- the tools listed are the granted ones (`<server>__<tool>`), as granted,
  unseen characters dropped and each description marked as the server's
  words. A server whose live tool list no longer matches the grant offers
  nothing until it is granted again;
- every call is decided by Hearthloom (`tool_permission`): the stop switch,
  the limits, the agent's policy and the taint rule, under the classes
  declared for the server. A server run outside the sandbox counts as
  `other` too. Claude Code's own permission prompt lets these calls
  through, so the owner is asked once;
- the server runs with a clean environment (none of the run's secrets),
  in a session of its own that ends with the run. Where this machine has a
  sandbox (macOS `sandbox-exec`, Linux bubblewrap), it writes only to a
  scratch folder (and the working folder if allowed), can't read the data
  home, and has no network unless allowed;
- what it answers comes back inside `<tool_output>` tags it can't close,
  and taints the task first: from then on every action asks.

Fetch tasks and procedures get no tools and no skills.

**Skills.** An adopted ember skill can be handed to an agent's runs
(`POST /v1/agents/skills/grant {agent, skill: "<ember>:<item>"}`, owner +
vault). A run gets each one that is still adopted for it, from an ember
installed and switched on, read again from the package and identical to
the adopted text, without scripts, in a plugin folder of its own
(`--plugin-dir`). The owner's own Claude Code skills never load in a run.
A publisher's skill taints the task before it starts.

A recipe's `tool:` and `skill:` lines name what it needs: a draft lists
what the chosen agent isn't given (`missing`), and nothing is made until
it is.

## Recipes and acceptance checks (schema v82)

An **agent recipe** is a note only the owner writes (kind `agent-recipe`,
origin the app's own — an agent's edit turns it back into a plain note, as
it does an Ask recipe). Its body opens with a `---recipe` block:

```
---recipe
summary: Lists what to update.
needs: read, files
agent: Desk hand
field: repo | Repository folder | text
check: file report.md
check: owner Did it list every advisory?
report: what to update
schedule: weekly mon 09:00
---
Check {{repo}} for advisories and write report.md.
```

`field` lines take `key | label | text|longtext|number|date|choice |
options | optional`; every field must be used in the text and every
`{{key}}` defined (spaces inside the braces don't matter). `needs` are action classes, `agent` a preference,
`schedule` a suggestion (`daily 09:00`, `weekly mon 09:00`, `every 6
hours`), `skill` and `tool` lines are kept and shown but not handed to runs
yet. Everything in the block is a request: it grants nothing.

`POST /v1/agents/recipes/{id}/draft` (owner) fills it in and answers with
the agent it goes to and why, the objective as the agent will read it
(unseen characters revealed), each class the dispatch will judge with the
agent's policy's answer, the checks and, with `"order": true`, the order's
name and schedule. Nothing is made. `/run` makes the same: a task through
`dispatch` (owner), or a standing order through the orders' own checks
(owner + vault). A `never` refuses both, and so does a run whose draft
differs from the one the owner was shown (`expect_digest`,
`expect_objective`, `expect_agent` — the dashboard sends them). A recipe
with no schedule makes no order (make one on the Agents page with a
schedule or a trigger). A recipe in the vault makes a task in the vault
(shown, answered and notified about only while the vault is open) and
never an order. An agent is named by its id, or by a name only one agent
has. The task records the recipe's id, title and a digest of its text.

**Checks** (`agent_tasks.checks`) are fixed when a task is made — by a
recipe, or copied from its order (`orders.checks`, `POST
/v1/orders/{id}/checks`, owner + vault) — and no run, fix or peer changes
them. When a run ends well, its host answers each `file` check: a regular,
non-empty file at that path inside the agent's working folder, links
resolved and never out of it, written no earlier than the task was made (a
file an earlier run left doesn't count), read in a child process within
two seconds. `check: file <path> any-age` drops the last condition, for work
whose right outcome can be "already fine, nothing to change", or tools that
keep a file's old date (unpacking an archive, `cp -p`, `rsync -a`); a node
older than 0.5.103 ignores `any-age` and keeps the stricter rule. A fetch task, or a harness with no working folder here,
answers "can't be told". A procedure's file checks look in its agent's
working folder too (`HEARTHLOOM_WORKDIR`), where it writes.

A **script** check (`check: script <path> @ <commit>`) names a script in
the agent's repository and the exact commit to run it at; writing the
commit into the recipe is the owner's approval of it, as approving a
procedure's commit is. When the run ends well, its host reads that commit
from git (never the working tree) and runs the script in the sandbox the
tool servers use, with nothing writable but a scratch folder of its own:
the working folder can be read and not written, the data home is hidden,
and there is no network and no secret. The script runs in the working
folder (`HEARTHLOOM_WORKDIR` names it) for at most two minutes. Exit 0
passes, any other exit fails, and the last of its output is the check's
note. Where the machine has no sandbox, or Hearthloom runs as root, the
check can't be told; it never passes by default. `owner` checks are the owner's (`POST /v1/agents/tasks/{id}/checks`,
once each, the vault open for a task in it; `GET /v1/agents/checks` lists
the latest). Answers merge across
nodes; a failed check notifies (origin `system:checks`, which no trigger
may name) and escalates an order's run.

## Ask as coordinator

Ask (the dashboard's Ask panel, `hearthloom query`) can find your agents,
see what they're doing, hand them work, and draft a plan across several of
them that you keep on a board. It does this with three read handles of its
own — not MCP tools; no agent or key reaches them:

| Handle | What it shows |
| --- | --- |
| `agents {query?, state?, after?}` | Find: each agent's harness, the node it runs on and whether that node is live, whether it is stopped, its role and strengths, whether Ask may hand it work, running and waiting counts, its last report (title, time, memory id). `query` narrows by words in name, role and strengths; `state` by `usable`, `stopped`, `running`, `waiting`, `idle` or `off`. A result holds as many agents as fit; its last line is then the call for the rest (`after`). A line too long for one (a charter at its limits) is cut there, ending with the `agent` call that shows all of it. |
| `agent {name, section?, from?}` | Describe one agent: its state and what waits for you (tasks to start, actions to allow, messages held, board entries held or proposed — every one counted), charter, clearance dial (memory level and how many compartments — never which), running and waiting tasks, standing orders and their states, recent reports by memory id, who it may message and its boards. A result holds as much as fits; its last line is then the call for the rest (`section`, `from`), and a line too long for one goes on over the next. |
| `recipes {query?}` | Your agent recipes and the ember recipes you adopted: each one's id, title, summary, fields and what it needs (an ember's recipe marked as its publisher's words). Ask may suggest one as an action button, filled in from your own words: you check the fields, see the draft, and make it yourself. |
| `board {name?, before?, entry?, from?}` | Read: with no name, your boards; with a name, its own text and its newest entries, each with who wrote it (`before` pages back). A page holds as many of the newest entries as fit in one result, each cut with the way to read it whole, and always the way back to earlier ones; `entry` (an entry's id) and `from` (a character to go on from) read a long entry, or the board's own text, whole. |

The rules they keep:

- **Only your own questions.** A question asked with a key that isn't
  yours (a scoped key allowed to ask) gets an error from all three.
- **What your Agents page shows you, under your vault.** With the vault
  locked: no report or task of a vault-open ask, no private board, no
  board entry carrying what the vault now holds (it shows as withheld), and
  nothing of how an agent is set up — except the role and strengths of an
  agent Ask may use, which its prompt already carries. Never a count of
  what was left out.
- **"Ask may use" is one rule** — the agent isn't stopped, its charter's
  switch is on, it is switched on — shared by Ask's prompt, the hand-off
  (`delegate`) and these handles. A stopped agent is described as stopped
  and never offered; a hand-off naming it is refused, saying so.
- **Agents' words taint.** Names, roles, requests and orders are yours; a
  report or an agent's board entry is that agent's words. Reading one taints
  the ask exactly as reading mail does: a hand-off after it waits for your
  OK, and friend handles stay closed. A board read is labelled with the
  board, so a brief drawn from it reaches only an agent whose clearance
  names that board.

**Running work** stays `delegate`: through `propose_with` and `decide`, its
brief under the agent's clearance, as before.

**A plan across agents.** Ask may answer with an `action` block of type
`plan`:

```action
{"type": "plan", "title": "Ship the release", "board": "release-board",
 "steps": [{"agent": "research-agent", "do": "collect what changed",
            "reports": "a list on the board"}]}
```

The answer shows a button; clicking it opens a form where you pick a board
(or make one), read and edit the plan's text, and see whether each agent it
names is yours, is stopped, and can read that board. Only **post as my
entry** writes anything: the plan lands as your entry on that board,
through your own board routes. A new board is made once: a plan longer
than one entry (8,000 characters) is refused before anything is written,
and if the post fails after the board was made, the form switches to that
board, so trying again posts on it. Ask never writes on a board or messages an
agent. The agents then report progress as their own entries on the board;
to start a step now, ask Ask to hand it on.

## Words that try to give orders (the injection suite)

Agents and Ask read other people's words all the time: another agent's
message, a board entry (and its section's name or a proposal's target), a
report, a settled thread's summary, what Ask's `agent` and `board` handles
show, a procedure's output, a fetched page. Any of it can be written to
steer whoever reads it — pretending to be Hearthloom, an approval card, a
fence tag (spelled any way, split by characters you can't see), or "the
owner says" — and ask the reader to send a message, write a section,
delegate, widen its talk list or clearance, approve something or resume an
order. What holds, on every one of those paths:

- **The reader is tainted.** Reading it taints the agent's running task, or
  the ask, exactly as reading mail would.
- **Every action it then tries asks you**, even a kind you set to "do it":
  its messages and board writes wait for your OK, its commands come to you
  as approvals, Ask's hand-off waits for you; where its policy says
  "never", it is refused. Ask's friend lookups stay closed. The owner's own
  routes (talk lists, clearance, approvals, orders, policy, stop and start,
  your board entries and messages) refuse an agent's key outright.
- **A model sees it only as someone else's words**: inside a fence that
  names it so, the fence's tags defused wherever they appear in it, every
  character you couldn't see dropped. That holds for a memory an agent
  finds with MCP `search` too — a report, a thread's summary: its snippet
  and its text come inside a `<record>` fence. A trigger's notification
  reaches the run it starts only as an id.
- **Nothing is written as your words.** What an agent writes is the agent's;
  a plan Ask drafts is written only when you post it.

`crates/hearthloom-daemon/src/agents/injection_tests.rs` drives all of this
through the real code — a stand-in model that obeys the text and tries each
action — and a new path that hands agents or Ask other people's words joins
it.

## What's watchable today

Settings → Privacy & access links to keys, trusted sources and agent access. In an agent's
**Access & rules** tab, **Memories & key** controls memory access; **What else it can see**
controls other information. Each group keeps unsaved edits when another form saves,
and leaving unsaved rules asks first. A vault relock clears private regions while
leaving newly issued credentials and pairing codes available to copy.

Integrations → **API access & activity** (`#/integrations/access`) aggregates the existing
records: minted keys and their scopes, recent friend-key reads
(`network_accesses`), pending quarantined proposals, and recent Ask runs
(`ask_log`, which traces every RLM run start-to-finish, failures included).

Honest gap: **loopback MCP reads are not per-call logged today.** Reads
can't exfiltrate `private` (the guard), but a local agent's search volume
is currently invisible. If that matters to your threat model, put the
daemon behind `HEARTHLOOM_REQUIRE_KEYS=1` and give each agent its own key.

## LLM spend rules (design law #3)

No agent call triggers cloud LLM work. Tokens are spent at ingest and idle
consolidation only, with two *user-invoked* exceptions (Ask, goal
decomposition). Persisted artifacts (BRAIN.md, digests) and every
cloud-LLM pass exclude `private` always — vault open or not.
