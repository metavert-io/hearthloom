# The agent surface — read-only by construction

Every AI agent, plugin, and peer that touches a Hearthloom record goes
through the same narrow surface, and that surface enforces one posture:
**agents read; humans write.** This document is the contract; its
rules are enforced at read time.

## The four tools (MCP, `http://127.0.0.1:43278/mcp`)

Exactly four, permanently (add detail levels, not tools):

| tool | what it does | writes? |
|---|---|---|
| `search` | hybrid FTS+vector over episodes (`detail: summary\|full`) | no |
| `recall` | reconstruct a day/span/entity with citations | no |
| `traverse` | capped bi-temporal graph walk (`as_of` time travel) | no |
| `propose_memory` | *suggest* a memory | into **quarantine**, never the graph |

`propose_memory` is the only mutation an agent can express, and it lands in
a quarantine queue a human resolves on the Tend page. The RLM (`hearthloom
query` / Ask) follows the same rule at a higher level: it may **suggest**
writes as prefill buttons (```action fences → the Desk), but a human
completes every save. Two-phase, always.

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
count as reading for a Claude Code agent, and **whether Ask may use it**.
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

A Claude Code agent runs inside an **envelope** on its own machine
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
too. Where the machine can't hold part of the envelope (the sandbox off,
or unavailable — Linux needs bubblewrap and socat), that part counts as
open — with the network limited, every command but a read command then
counts as using websites — and the Agents page says so. A
run is judged by the envelope it was started with: changing the envelope
mid-run never makes a running task look more confined than it is. A folder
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
link to such a folder).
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
  paused or deleted. A resume starts fresh: no slot from before it runs,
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

## What's watchable today

The Integrations page's **agent access** card aggregates the existing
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
