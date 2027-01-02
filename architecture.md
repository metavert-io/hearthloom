# Hearthloom architecture

This is the map of the whole system: what the parts are, how data moves
between them, and which rules hold it together. It describes the code as
of 2026-10-05 (schema v51, release 0.5.59 plus the unreleased Ask and
provider work in CHANGELOG).

Read it when a task needs the whole picture. For anything narrower:

| You need | Read |
|---|---|
| Rules you must not break while editing code, deploy steps, gotchas | `CLAUDE.md` |
| One subsystem's contract | `docs/plugins.md`, `docs/mobile-client-contract.md`, `docs/agent-surface.md`, `docs/sources.md`, `docs/cli.md` |

Where this document and the code disagree, the code is right and this
document needs fixing.

## 1. What Hearthloom is

A personal second brain that the user owns outright. Everything a person
produces or receives (mail, calendar, messages, code, notes, health,
location, photos, AI conversations) is absorbed into one SQLite file and
a folder of plain files on their own disk. From that record the system
builds a knowledge graph, keeps a timeline, answers questions with
citations, watches for things the user said they care about, and can
share chosen slices with other people's brains.

Five design laws shape everything else:

1. **The user owns the substrate.** One SQLite file plus plain files.
   Every index can be rebuilt from the episode log. Nothing needs a cloud
   service to function.
2. **Zero gardening.** No feature may depend on the user maintaining
   links, tags or merges. The one exception is yes/no prompts on the Tend
   page.
3. **Retrieval is the product.** LLM tokens are spent at ingest and idle
   time, not on the query path. Search and graph traversal are always
   local. The two user-invoked exceptions are Ask and goal creation.
4. **The daemon is the sole writer.** Only `hearthloom-daemon` opens the
   database. Every write carries an actor and lands in an append-only
   log with an idempotency key.
5. **Provenance everywhere.** Every derived thing points back at the
   episodes that support it. Every episode carries source, trust tier,
   event time with timezone and uncertainty, ingest time, and a scope.

## 2. The shape of the system

```
 sources                      one node (laptop, or a hosted tenant)
 ───────                ┌──────────────────────────────────────────────┐
 exports, mbox, ics ───▶│ adapters ──▶ IngestBatch ──▶ ingest_apply     │
 git, iMessage, Photos  │                                 │            │
 iOS app (live feeds) ──▶ /v1/ingest/*                     ▼            │
 inbox drop folder ────▶│                          ┌──────────────┐     │
 plugins (sidecars) ───▶│                          │   SQLite     │     │
                        │   consolidation loop ◀──▶│  episodes    │     │
                        │   (idle: embed, extract, │  graph       │     │
                        │    classify, digest,     │  operational │     │
                        │    chapters, intents…)   │  ledgers     │     │
                        │            │             └──────┬───────┘     │
                        │            ▼                    │            │
                        │      LLM provider         read surfaces      │
                        │   (tiered, optional)   search · recall ·     │
                        │                        traverse · sql · Ask  │
                        └───────────┬───────────────────┬──────────────┘
                                    │                   │
              dashboard (embedded SPA) · CLI · MCP · /brain · iOS app
                                    │
              peer node (same owner, full trust)   friends' brains
              /v1/sync/* + push bus                (bounded trust)
```

A person usually runs two nodes: a laptop and an always-on hosted tenant.
They replicate to each other as equals. The laptop holds things only it
can see (the Photos library, iMessage); the tenant receives the phone's
feeds and does the idle-time thinking.

## 3. Code layout

Four Rust crates in one workspace, plus two sibling repositories.

| Crate | Role | Notable files |
|---|---|---|
| `hearthloom-core` | The substrate: schema and migrations, the store, config, secrets, providers, embeddings | `store/mod.rs` (migrations, vault, guarded SQL), `store/graph.rs`, `store/sync.rs`, `provider.rs`, `secrets.rs`, `brain_index.rs` |
| `hearthloom-adapters` | Turn external material into episode drafts. Never touch the store | one file per source: `mbox.rs`, `git.rs`, `ics.rs`, `apple_health.rs`, `facebook.rs`, `linkedin.rs`, `openai.rs`, `chatlog.rs`, `photos.rs`, `imessage.rs`, `chrome.rs`, `claude_code.rs`, `substack.rs`, `gmail_imap.rs`, `rewind.rs` |
| `hearthloom-daemon` | The only process that opens the database: HTTP API, consolidation, Ask, sync, plugins, the embedded dashboard | `http.rs` (about 230 routes), `consolidate.rs`, `rlm.rs`, `sync.rs`, `bus.rs`, `plugins.rs`, `virtual_source.rs`, `llm.rs`, `assets/` |
| `hearthloom-cli` | The `hearthloom` binary. Talks HTTP to the daemon and can run the daemon in-process | `main.rs`, `ops.rs` (auth, status, doctor), `eval.rs`, `registry.rs` |

The deployed artifact is the CLI binary: launchd runs
`hearthloom daemon run`. A standalone `hearthloom-daemon` binary also
exists and is not what runs in production.

Sibling repositories:

- [hearthloom-ios](https://github.com/metavert-io/hearthloom-ios): the iPhone companion. It posts device feeds to a
  node and is a client of the HTTP API (`docs/mobile-client-contract.md`).
- Hosting provisioners (Hearthlaunch is one): a service that runs hosted
  nodes. It talks to a node through the provisioner control plane; a
  self-hosted node needs none.
- [HearthFS](https://github.com/metavert-io/hearthfs): a separate
  filesystem project that Hearthloom mounts as a virtual source.

## 4. The data model

Everything lives in `~/.hearthloom/` (override with `HEARTHLOOM_HOME`):
`hearthloom.db`, `raw/` (original content by date), `notes/` (markdown
files), `archives/` (large exports and their sidecar indexes), `inbox/`
(the drop folder), `plugins/`, `BRAIN.md`, and `.env.sealed`.

The tables fall into five families. Knowing which family a table belongs
to tells you how it may be written, whether it can be rebuilt, and how
it syncs.

### 4.1 Episodes: the ground truth

`episodes` is an append-only log. One row is one thing that happened:
an email, a commit, a calendar event, a workout, a day of health data, a
conversation. Its content is never edited after ingest.

Every episode carries:

- `source` and `source_ref`, unique together. The id is a hash of the
  two, so the same item ingested twice, or on two nodes, becomes the
  same row.
- `event_time` with timezone offset and an uncertainty level, plus
  `ingest_time`. The two clocks are the basis of the bi-temporal model.
- `trust`: `self` (the user's own words and activity), `imported`
  (other people's writing, such as inbound mail, message threads, web
  page titles, chat assistants' replies, calendar invitations, scans), or
  `agent` (something Hearthloom or an agent wrote). Since v61 a `self`
  claim from a source others write lands as `imported`
  (`store/provenance.rs::trust_for`, applied in `apply_batch`).
- **An origin** (v61, `episode_origin`): who first wrote it (an import,
  the user, an agent's key, the phone), on which of the user's nodes and
  when, who let it in when someone else proposed it, the agent task that
  produced it, and the route it took between the user's nodes to reach
  this one. Recorded on arrival, inside the ingest transaction; a synced
  episode's origin travels beside it on the episodes leg and each node
  adds itself to the route. Episodes from before v61 answer from the row
  itself: a local write names its writer, a synced one only the node
  that sent it. Shown as "How it got here" on every memory, by
  `hearthloom provenance <id>`, and to Ask through `read_episode`.
- `scope`: `work`, `personal`, `family`, `health` or `private`.
- `derivation`: `observed` (absorbed from a data flow), `declared` (the
  human stated it) or `inferred` (Hearthloom concluded it, citing
  evidence). This is the epistemic ledger: Ask can answer from facts
  only.
- `superseded_by`: lifecycle metadata for the supersession pattern below.

Scope and supersession are metadata and may change. Content may not.

**Supersession.** When an episode needs a fuller replacement (a day's
photos after a second device syncs, a health day after a later export),
the replacement is minted under a versioned ref (`<base>#r2`) and the
older revisions are marked superseded. Because ids are deterministic,
two nodes minting the same revision converge on one row, and the marking
is derived from the ref on receipt, so it syncs with no wire change. Only
the record's own revisioned sources (photos, visits, contacts, trips) do
this for any writer; an ember's `#r<n>` (0.5.82) supersedes only what that
same ember wrote, judged by each episode's recorded writer (its origin),
so it too converges on every node and can never hide anyone else's
record. The growing sources (Chrome and iMessage days, Claude Code
sessions — `GROWING_SOURCES`, core `store/growing.rs`) name every copy,
the first read included, by how many items it holds (`<base>#r<n>`,
decided by the local import in daemon `local_import.rs` against the
fullest stored copy; each text carries its true count, so a size-capped
text still counts) — so two machines' first reads of one day are
different copies and both nodes end up with the fuller one. On receipt
the copy holding the most stays live — an unversioned base (an earlier
version's) counted from its text, so a smaller copy read on another
machine never hides a fuller one — whatever the order copies arrive in.
The copies of a day or session (and a Chrome day with the named day it
replaced) are one record: a new copy takes the record's label and its
retirement, a private label given to any copy, by any path, spreads to
the others with the same stamp — a copy private already takes the newer
stamp too, so the latest decision is what every copy is measured by (and
the scope leg takes it to every node whatever copies each holds) — and a
retirement takes every copy, and what any of them seeded, whichever
arrives first. A Chrome day keyed by its profile replaces a day earlier
versions stored under the profile's shown name only when it holds all of
it — at least its visit count, the visit it opens with, and every visit
line it shows except where the newer day leaves lines out (a long day
keeps its first and latest lines) and the older one does too (a day shown
whole must show in full) — so same-named profiles never displace each
other.

**Retirement** (schema v59) is supersession by nothing: the person takes
a memory, or a whole source, out of the record (a phishing mail, a bad
import) and `superseded_by` becomes `retired:<id>`. Every reader of the
record honours supersession (a test fails the build on one that
doesn't), so the memory leaves search, Ask, the timeline, the galaxy,
BRAIN.md and the friend surface at once. What it fed is switched off
with its prior state saved in a node-local undo record: its entity links,
its edge support (an edge left with none is retracted), goal matches,
opportunities, map points and galaxy pairings; the briefs and
opportunities derived from it retire with it; entities that existed only
because of it are hidden; about-me beliefs that cited it go back to Tend.
Summaries that read it (digests, weekly reviews, chapter headings — they
record their inputs) are rewritten without it rather than patched. The
retirement EVENT syncs; each node applies it to its own rows, and one
undo, anywhere, puts everything back everywhere. See `store/retire.rs`.

**Owner repairs** (schema v69) replace a memory an earlier version stored
wrongly — mail left encoded, a calendar event that took in its alarm's
text — which importing again can't fix (the ref keeps its first text; a
retired ref never lands again). The owner runs `hearthloom repair mail` or
`hearthloom repair calendar --file …` (a dry run unless `--apply`); the
daemon reads the original again with the current importer (mail from the
node's own archives: every archived copy under the Message-ID, the one
outside Spam and Trash with the memory's date and sender, left alone when
such copies disagree or while any archive can't be read; calendar events
only where the .ics importer stored them, never the phone's live feed, and
an event stored under an earlier ref only when its Event entity holds the
UID — a UID that merely begins the same way is another event) and the
corrected copy lands as
`<base>#repair:<hash>`, written as `repair:owner`. Whether an episode
replaces another is decided by that recorded writer, never by its ref —
mail and calendar refs are chosen by senders — and only the repair itself
may write as it, so a look-alike ref from anyone else replaces nothing, on
any node. Each node settles a repaired record (the memory and its
corrected copies) from what it holds: the newest copy (by when the
newest run that made it began, which every node knows alike) whose run
wasn't undone stands in view, the rest behind it; copies share the
record's label (a private one spreads — also to corrected copies whose
original never reached the node, which keep the message private there; one
the owner takes out of the vault comes out for the whole record), and its
retirement (also on a node that held a copy from before it knew the rule,
once the run reaches it). A run is a synced row carrying the copies it
made (`repair_copies`, v71, a set every node unions — two nodes can make
the same copy under runs of their own; a row sent again carries only the
copies recorded since the peer's cursor);
undoing it brings the original back in view on every node, hides the
copies it made even where the original hasn't arrived yet, and can't
itself be taken back. Every node publishes `roles.repairs` in
the node list; applying is refused while a node seen in the last 30 days
— or the node this one syncs through, however long ago it was seen —
lacks it (it would show the corrected copy beside the original), unless
the owner says otherwise. The same
mechanism repairs ChatGPT conversations (`hearthloom repair chatgpt
--export …`: the branch each ended on, replacing only a transcript with
abandoned turns mixed in whose every turn the export holds; "do not
remember" into the vault before any copy lands) and Apple Health days and
workouts (`repair health --export …`; a day only when the export holds
every tracker and measure it shows — a sleep stage of a tracker whose
night isn't shown counts as held). Sources
with a revision rule of their own are re-minted under it instead of
getting a `#repair:` copy, still written as `repair:owner` under the run:
`repair copies` re-mints growing sources' days and sessions stored under
an unversioned ref from their stored text (each node re-mints its own
when the run reaches it, and the growing rule shows the fullest copy
everywhere), and `repair photo-days` re-mints a photo day whose count is
inflated by duplicate photos under its next revision when the photos held
here cover every one it shows, its ledger set with it. Every node checks
that coverage for itself: the correction stands on another node only over
the copies of the day it holds there (by that node's photos, whenever
they arrive), takes the day's private label there, and a node's finalize
pass mints past every revision it stores — past another node's only when
its photos hold every one that copy shows. Undoing a re-mint
puts the copy that stood before back in view (a photo day's ledger at the
run's revision, so the next finalize mint goes past it), a copy of an
undone run that arrives later stays behind — behind the original's id
when the original hasn't arrived yet — and asking again doesn't make
an undone correction again. A later read of the owner's files that puts
an undone `copies` copy back in view is recorded (`repair_revived`, v72)
and travels with the run, so every node puts it back (one that holds the
copy but not yet the original too). See
`store/repair.rs` (the rule) and daemon `repair.rs` (the scans).

### 4.2 The graph: derived, bi-temporal, reversible

`entities`, `entity_attributes`, `episode_entities`, `edges` and
`edge_provenance` form a knowledge graph over the episodes.

- Entities are people, organisations, projects, places, devices and so
  on. Identity is attribute-based: an email or handle bound to an entity
  is what makes two mentions the same person.
- Edges carry four timestamps: when the fact was true in the world
  (`t_valid`, `t_invalid`) and when the system believed it (`t_created`,
  `t_expired`). A contradicted edge is invalidated, never deleted.
- Merges are reversible events (`merges`, `merge_review_queue`). The
  system prefers to under-merge and to ask on the Tend page.
- `entity_renames` is an append-only audit trail replayed on the peer by
  type and name, because entity ids differ between nodes.

The graph can be regenerated from episodes plus the verdict ledger
(`extraction_verdicts`), which records what each extraction pass found
and at which model tier.

### 4.3 Indexes: rebuildable

`episode_fts` and `notes_fts` (FTS5), `chunks` and `vec_chunks`
(embeddings, with a sqlite-vec index), `location_points`,
`metric_points`, `semantic_pairs`, `note_links`, `note_neighbors`,
`lint_findings`. Any of these can be dropped and rebuilt.

### 4.4 Operational tables: primary and mutable

Tasks, notes, goals and the self-model are the user's present tense.
They are edited in place and cannot be rebuilt from episodes.

- `tasks`, `task_templates`, `task_mentions`; `agent_todos` (v86), the
  tasks agents make and the work suggested for one (see "Agents: the to-do
  list")
- `notes_index` with the bodies as markdown files under `notes/`
- `intents`, `standing_queries`, `intent_matches` (goals and what they
  have caught)
- `self_model` (propositions about who the user is, each declared or
  inferred, gated by Tend)
- `relationships`, `opportunities`, `privacy_rules`, `quarantine`
- `owned_sources` (v68): the parts of sources others can write that the
  user says are theirs (see "Trust in content")
- `orders` (v78): standing orders — work an agent does on a schedule or a
  trigger (see "Agents: standing orders and procedures"); each run is an
  `agent_tasks` row naming its order and slot
- `board_entries` (v79): the entries of boards (notes of kind `board`),
  each with its writer; `agent_messages` (v79) — messages between agents
  and the owner, a log on a sync leg of its own rather than the mirror (see
  "Agents: coordination")

Because they are primary, every create, change and delete appends a
full-content post-image to `op_journal`. That journal is what makes a
deleted task restorable, and it is the only channel through which
deletes cross between nodes.

When operational items complete or settle, they mint episodes (a
finished task, a settled note), which is how the present becomes part of
the record.

### 4.5 Registries, ledgers and device feeds

- Registries: `sources`, `social_connections` (a friend list is a claim,
  not evidence, so it is not turned into entities), `contact_card`,
  `plugins`, `plugin_kv`.
- Ledgers: `mutations` (every write), `ask_log` (every Ask with its
  trace), `llm_usage` (one row per LLM call), `ingest_log`, `syslog`,
  `health_points`, `notifications`.
- Device feeds: `health_sample`, `photo_point`, `photo_day` and
  `photo_replaced` (the keys earlier scans gave photos, never stored
  again), `location_observation` and `visit_day`, `device_state`,
  `movement_observation` and `trip_day`. Raw samples land here and a
  finalize pass turns each closed day into episodes.
- The movement layer (v60): `movement_observation` holds spans of
  travel with a `subject` — `me` (the phone's motion segments) or
  `vehicle:<ember>:<id>` (a car's own drives, posted by an ember). A
  car's drive is the car's until the trips pass decides the person was
  in it: their phone in a vehicle at the same time makes it theirs
  (`trip`, absorbing the phone's own trip episode); their phone on foot
  or a dwell far away makes it someone else's (`vehicle_drive`, filed
  under the car's scope for others, never on the person's map). The car
  exposes no driver identity, so `vehicle_profile` (per-car settings:
  decide by phone / always me / never me, who drives when you're
  aboard, household drivers) and `trip_attribution` (a yes/no on Tend
  when the evidence can't tell) fill the gap. Trip refs carry a
  fingerprint of the day's output, so both nodes mint the same episodes,
  and the pass re-asserts its set if a peer's stale revision lands.
- Access: `users`, `sessions`, `api_keys`, `oauth_clients`, `oauth_tokens`, `grants`, `shared_items`.
- `consolidation_state`: a key-value table for watermarks and settings.

### 4.6 Schema changes

Migrations run on open, keyed by `PRAGMA user_version`. Every table must
be classified as exported or excluded-with-reason in
`store/export_all.rs`, and every directory under the home in the
daemon's `export.rs`. A test fails the build on an unclassified table,
so new data cannot silently escape the full export.

## 5. Ingestion

All ingestion ends in the same place: an `IngestBatch` of
`EpisodeDraft`s applied by `store/ingest_apply.rs`, the single write
path for episodes. A draft names its source, ref, kind, title, body,
event time, trust, scope, and any entities and edges the adapter could
determine structurally.

Four ways in:

1. **Adapters over exports and local stores.** Each adapter in
   `hearthloom-adapters` reads one kind of material and emits drafts.
   Those that need macOS privacy permissions (iMessage, Photos) run
   daemon-side through `/v1/ingest/local`.
2. **The inbox drop folder.** Files placed in `~/.hearthloom/inbox/`
   (zips, tgz, mbox, ics, conversation exports) are recognised and
   ingested. Archives unpack in-process, plain files and folders only,
   within what the disk can spare; a recognised export is staged into
   `archives/<key>` for its run-now import, never while that import runs.
   Very large mail archives are refused there and go through the
   filtered pipeline.
3. **Live device feeds.** The iOS app posts to `/v1/ingest/*`: health,
   photos, contacts, calendar, reminders, location, motion, media, scans
   and focus state.
4. **Live pulls.** `gmail_pull` fetches new mail over IMAP into a rolling
   archive. Since 0.5.81 the live watch (`gmail_watch.rs`) keeps an IMAP
   IDLE connection open on the node where Gmail is connected and runs that
   same pull within seconds of new mail, with a catch-up every few
   minutes; the consolidation pass stays as its backstop. Since 0.5.98 a
   node can watch several mailboxes (`mailboxes.rs`): each has its own
   IDLE connection, pull cursor, live archive, pull lock and settings, and
   a refused password stops only that mailbox. Every Gmail connection has
   a deadline on each step, so a stalled one fails instead of holding its
   mailbox. A pull also re-reads the labels of the mail it already holds
   (the newest every time, the rest of its live archive in turn), so a
   message starred later becomes a memory, reaches the Desk and the
   embers' watches (as far as its thread's privacy and class allow), and
   shows its labels as they are now in search. The labels are recorded
   together with the list of messages still to be shown to triage and the
   watches, so work a stopped pull left undone is finished by the next
   pull, before it connects; a list or labels that can't be read stay for the next try,
   never read as done, and an index rebuild that can't read the old index
   leaves it in place (the pull's cursor and the re-read's place in the
   archive likewise: an index that can't be read is an error, never
   "nothing recorded"). A message Gmail can't answer about is left out of
   a re-read, not the rest of its batch, and the mail still to be shown is
   shown even when Gmail can't be reached; a message that joins a thread
   later but was written earlier leaves the thread's latest message — what
   triage reads — as it is (a latest dated in the future isn't believed: a
   sender chooses the date). A message's privacy is read again after its memory
   is made, since the memory can arrive private; a message found private
   then makes the thread it joined private, so no model sorts it — a label
   re-read does so straight from the record, before it reads the index
   again, so a sorted thread doesn't stay in view when that read fails.
   Triage also looks each thread's memories up again just before a model
   reads it, by every key the thread index kept for them (v70), so a
   memory that turned private some other way leaves no private mail to
   sort; a message recorded before v70, or one another node recorded in a
   thread that reached this node (the thread index is each node's own),
   has those keys read from its live archive here, and a thread whose
   keys can't be read there waits — not sorted, its label left as it is —
   until they can be (a node that took over another node's mailbox holds
   none of its archive); a thread found waiting is passed over unread until
   it or the live archives here change, or ten minutes pass. While a
   private promotion an earlier version kept under a Gmail uid is in the
   vault, no message can be told apart from it: mail is held (readers
   count every message private; a viewer whose vault is locked sees no
   mail thread, draft or ember's queued message at all, though no thread
   is relabelled; nothing records a thread as private on that account —
   the pull, triage, embers' queues, draft requests and the backfill
   wait), the log names
   that memory, and so does the triage status for an owner whose vault is
   open. Only a promotion a person may have made holds mail — not a
   memory an importer, someone else's key or one of the owner's own
   devices wrote; one whose writer isn't
   known does — whatever its source is registered as now, or whether it
   is registered at all.
   Mail from any of the owner's mailboxes, or an alias listed on one, is
   the owner's own.

Adapters mint entities structurally where the source is unambiguous (a
sender's address, a calendar attendee, a repository). Anything needing
judgment is left for the extraction pass.

### Materialized and virtual sources

A source is either copied into the episode log or left where it is.

- **Materialized** sources become episodes, and law 1 applies in full.
- **Virtual** sources stay at origin and are queried on demand: HearthFS
  mounts, whole mail archives through a sidecar index, the Apple Health
  numeric series. They are best-effort; an offline mount degrades to a
  clear error and the substrate never depends on one.
- **Promotion** copies one virtual item into the record on purpose, with
  origin and fetch time recorded. Untrusted origins are quarantined
  first.

A large archive can be both. The Gmail Takeout is materialized for its
core strata (sent, personal, starred) and virtual for all of it.

**Mail threads (v63, `store/mail.rs`, `mail_triage.rs`).** The action
half of mail: each message the Gmail pull fetches is observed into a
thread (by its headers; the id hashes the root message id), owner rules
decide first, and a tool-less model sorts what is new (needs a reply, a
time, a look; fyi; ignore), quoting the words that decided it. Threads
and rules mirror; the Desk shows what waits on the owner.

**Embers watching mail (v64, `store/mail_watch.rs`, `mail_embers.rs`).**
An ember granted `mail.watch` registers watches (sender, domain, words,
labels, triage class). The node that watches Gmail checks each new
message against them, and each triage label too, and queues matches per
ember — only for mailboxes the owner lets embers see (an added mailbox
starts hidden from them). The queue syncs on its own leg, so the ember reads it, with a
cursor, on whichever node it runs. The owner's view for that ember
(headers, a snippet, or the text) and a fresh privacy check are applied
when it reads; the check finds the message's memory under any key the
mail import can have given it. Watches and views mirror like mail rules.

**Reply drafts (v65, `store/mail_draft.rs`, `mail_drafts.rs`).** A
request (the owner's words, or an ember's finished text) is a mirrored
row that remembers its mailbox. The node that handles that mailbox
(`mailboxes::duty`: of the live nodes that watch it, the one with the
smallest id) takes it, reads the thread from its live archive, has a
tool-less model write the reply, and APPENDs it to the folder Gmail marks
`\Drafts` with the `\Draft` flag in the mailbox the person wrote to,
from the address they wrote to when it's one of the owner's
(`gmail_imap::save_draft`; the message itself from `mail_compose`, 7-bit).
Nothing is sent or changed. Triage works the same way: each thread is
sorted once, on the node that handles its mailbox.

**Google Calendar free/busy (`google_calendar.rs`).** A PKCE sign-in with
the owner's own Desktop-app client (`calendar setup`) or, when a registry
is configured, Hearthloom's shared one (published at the registry's
`/.well-known/hearthloom-oauth`). On a local node a loopback listener
(ephemeral port, only while a sign-in is pending) finishes it when the
browser is on the same machine; elsewhere the landing address is pasted.
A hosted node signs in with Hearthlaunch's Web client: Google returns to
Hearthlaunch, which checks the state the node signed with its provisioner
secret and forwards code + state to the node's own
`/oauth/google/callback`; only the node holds the PKCE verifier and the
tokens. The refresh token is sealed with the client that made it. Free
windows = working hours (node settings) minus free/busy blocks; drafts
about a time get them in the prompt (in the other person's zone too, from
their Date header, and the owner's scheduling link). Embers get free
windows only, through `calendar.availability`.

A mail archive's sidecar indexes the headers when it is built, and its
message text and links in the background afterwards (`mbox_text.rs`; big
archives wait for the owner). It keys each message by the mail import's
key for its Message-ID, and a rebuild and the writes it carries over
(labels re-read, the pull's cursor) take turns on one lock per archive.
The mail imports read the privacy rules over each whole message too
(`mbox_text::rules_match_message`), so a memory, whose stored text is
cut, is labelled as its archived message reads. A copy stored before
under the same Message-ID keeps its own label: what the rule matched can
lie where its stored text doesn't reach, and other mail written under
that Message-ID (the sender's choice) reads the same there. Only an
import asked to be private moves such a copy into the vault, when it has
the same date, sender and text (a copy an earlier version left encoded
counts through its repair's corrected copy). A link target the cut leaves out keeps its
host in the stored text, so a domain rule made later still finds the
memory; a message with more hosts than their room holds is stored
private. Archives are read in place, so every read
goes through `virtual_source::{search,fetch}_for_viewer`, which applies
the privacy rules and the caller's vault — the rules to the whole message,
decoded, and the vault to the message's memory under any path that
reaches it (a promoted message is stored under its Message-ID, looked up
under every source the record holds, registered or not, and matched by
the message's identity rather than how its Message-ID header is written;
one an older build kept under an archive's `at:` path is known by the
Message-ID its stored text names, and while one kept under a Gmail `uid:`
path — which can't be identified — is private, every message counts as
private). Each node lists its archives in
the node list, and Ask on any node can search an archive another node
holds (see "Lookups on another node" below). Where Gmail is connected, the `gmail`
source (`gmail_search.rs`) searches the whole mailbox with Gmail's own
search, read-only — every mailbox connected there at once, newest first —
so no archive file has to travel for Ask to reach old mail. An archive file itself has a home: the node that keeps
archives (`archives_place.rs`) — always on, chosen from the synced node
list — brings it in through the hub in checked, resumable chunks, and
the node it came from stops offering its copy (deleting it is the
owner's call).

## 6. Consolidation: the idle-time mind

`consolidate.rs` runs a cycle shortly after start and every six hours.
It is where derived knowledge is produced and where almost all LLM
spending happens. It works, with less to say, when no provider is
configured.

The fixed part of a cycle, in order: refresh local sources, index
locations, backfill embeddings, update the vector index, decompose new
goals into standing queries, run goals against new episodes, write the
daily digest, classify scopes, extract entities, write monthly chapter
headings, and expand fresh goal matches into cascades.

Further passes are user-configurable automations, each with its own
cadence, tier and on/off switch: daily digest, chapters, friend
activity, Gmail pull, the day-finalize passes (photos, health, trip
reconcile, visits — trips first, since your drives' endpoints feed
visits), semantic pairs, opportunity scan, relationship briefs, lint,
topic pages and the weekly review.

Rules the passes follow:

- **Everything an LLM writes lands as an episode or a label with a
  mutation.** A digest is an episode from source `consolidation`;
  extraction adds links; classification sets a scope. Nothing is edited
  silently.
- **Inferred conclusions go through Tend.** Self-model propositions,
  merge candidates, opportunities and topic-page revisions are proposals
  the user confirms.
- **Private scope never goes to a cloud model**, whether or not the
  vault is open. It is also excluded from persisted artifacts such as
  BRAIN.md and digests.
- **Some sources are never sent for extraction** (`mbox`,
  `apple-health`): the volume would burn months of budget and the
  adapters already mint their entities.
- **A pass may not hold a runtime thread for long.** Store-heavy passes
  run on blocking threads, take the store lock in small batches, and
  sleep between them. Each pass logs its duration.

A laptop paired with a healthy, key-holding tenant delegates the LLM
passes to it and runs only the local ones.

`BRAIN.md` is regenerated at the end: a byte-stable index of at most 200
lines (self-model, what each source holds, top entities, recent activity,
a schema cheat sheet) that agents load at session start. "## Sources"
(0.5.82) gives each source's live, non-private episode count, its kinds
and its date span (`Store::source_shares` + `source_lines`; names printed
only when they're plain identifiers). Ask gets the same per-source lines,
in the asker's own vault view, as its episode inventory — every source up
to 60, so a small source on a large record is never left out.

## 7. The LLM layer

`core/provider.rs` defines a tiered provider. Every call site declares
how much reasoning it needs, `low`, `medium` or `high`, and the active
provider maps each tier to a model the user chose.

- **Providers**: Anthropic (default), OpenAI, Gemini, Grok, and
  `custom`, which is any OpenAI-compatible endpoint by base URL (Ollama,
  LM Studio, vLLM, OpenRouter), key optional.
- **One active provider, with per-tier routes.** The active provider
  serves every tier unless a tier is routed elsewhere, for example low
  to a local model. `RoutedProvider` does the dispatch.
- **Every call goes through `daemon/llm.rs::call`.** It times the call
  and writes a row to `llm_usage` on success and on error. Tokens are
  the stored truth; dollar cost is computed at read time from a price
  table that config can override.
- **Prompt caching.** Anthropic calls send the system prompt as a cached
  block, so a multi-round caller pays for it once.
- **Stop reasons** are normalised (ended, truncated, refused) and passed
  up so a caller can tell a cut-off reply from a malformed one.
- **Keys** live in `.env.sealed`, encrypted with a master key in the
  login keychain. The daemon decrypts in memory at boot.
- **Failure handling.** A billing or credential refusal sets a blocked
  state that pauses the passes until the user resumes them.

What syncs and what does not: the active provider, its tier models and
the sealed key travel to the user's own peer. The custom endpoint's
address and per-tier routes are node-local, because a loopback address
is meaningless on another machine.

Embeddings are separate and always local: a small ONNX model run
in-process. Without the model files, search falls back to text only.

## 8. Reading the record

### 8.1 The fast paths

These spend no LLM tokens and are fully local.

- **Search** (`store/search.rs`): FTS5 with BM25, fused with a vector
  leg by reciprocal rank. The vector weight is deliberately low (0.05):
  it backfills recall and does not rank.
- **Recall** (`store/recall.rs`): what happened on a day, in a span, or
  around an entity.
- **Traverse** (`store/graph.rs`): the neighbourhood of an entity,
  always capped per node. An uncapped traversal of the full graph froze
  the daemon once.
- **Browse** (`store/browse.rs`): faceted, paged reads over the raw
  tables for the dashboard's workbench.
- **Guarded SQL** (`Store::read_query`): read-only, single statement,
  row-capped, with the vault enforced by shadowing table names with
  filtered temporary views and by SQLite's authorizer, which holds every
  table a query reads to its class in `store/raw_sql.rs` (filtered, open,
  vault-only, never) and refuses writes, transactions, ATTACH, and any
  pragma or function not listed there.

### 8.2 Ask: the deep-query engine

`daemon/rlm.rs` is the one place a user-invoked question spends LLM
tokens. The model is put in charge of its own data access: each round it
either requests evidence or gives a cited answer.

- **Handles**: `search`, `recall`, `traverse`, `read_episode`, `sql`,
  `map`, `llm_usage`, the virtual-source handles (`vsearch`, `vfetch`,
  `vquery`), the friend handles (`nsearch`, `nfetch`, `ntasks`,
  `nrels`, `nnotes`, `nnote`, `noffer`, `sharing`), and the roster
  handles (`agents`, `agent`, `board` — see "Ask as coordinator" below).
- **Budget**: at most 8 rounds on the high tier. A round may batch up to
  4 independent calls.
- **Seeded start**: the hybrid search on the question is run before
  round 1 and handed over, so a simple lookup needs one model call.
- **Previews, not dumps**: large results stay server-side and the model
  sees a capped preview, so it learns to aggregate in SQL.
- **`map`**: the single level of fan-out. It runs a query of up to 40
  rows and has the low tier read each row against one instruction. It
  exists for questions where every row must be read. Sub-calls get no
  tools, and private rows are always excluded.
- **Citations are checked.** An id the model cites that never appeared
  in its evidence is removed and the answer is flagged.
- **Read-only, with suggestions.** Ask never writes. It may embed an
  action block that the dashboard renders as a button prefilling a task,
  a goal, a promotion, a "keep this finding" or a plan for a board; a
  human completes every save.
- **Charts**: the answer may carry chart specs that one dependency-free
  renderer draws as inline SVG.
- **Tracing**: every ask is stored in `ask_log` with its full
  transcript. Follow-ups share a thread, and the history lists one entry
  per conversation.
- **Conversations are private as a whole**: one question asked with the
  vault open seals every turn of that conversation while locked — it is
  absent from the history and unreachable by any route.

Two safety properties are enforced in code, not in the prompt. Tool
results enter the conversation fenced as data. And the friend handles,
which send a model-chosen string to another person's node, run only when
the user's own words name that friend and before the ask has read
content the user did not write.

The design deliberately stops at one level of sub-calls; the reasoning
is in the design log 2026-10-05.

**Restricted Ask.** A key limited by compartments, or bound to an agent
(a connected app), may hold the Ask grant; its asks run restricted. The
mode is decided from the access the middleware resolved for the request.
Only `search`, `recall`, `traverse` and `read_episode` run, all through
the store's filtered readers. The system prompt is fixed text holding
nothing of the record. Every result and every citation is checked again
under the request's access, and the ask never hands work on. Its asker is
the server's name for the key (`agent:<id>`), and it continues only its
own conversations.

**Ask as coordinator** (`daemon/agents/coordinator.rs`). Three read
handles let Ask find the owner's agents, see what they are doing and read
the boards they work on — few handles with arguments, never one per
question:

- `agents {query?, state?, after?}` (find): each agent's harness, host and
  whether it is live, whether it is stopped, its role and strengths,
  whether Ask may hand it work, running and waiting counts, and its last
  report. As many agents as fit in one result; `after` goes on from the
  last one shown. A line too long for one (a charter at its limits) is cut
  there, ending with the `agent` call that shows all of it.
- `agent {name, section?, from?}` (describe): its state and what waits for
  the owner first, then its charter and clearance dial (never its
  compartments' contents), running and waiting tasks, standing orders and
  their states, recent reports by memory id, whom it may message and its
  boards. As much as fits in one result; `section` and `from` go on from
  where it stopped, and a line too long for one goes on over the next.
- `board {name?, before?, entry?, from?}` (read): the boards, or one
  board's text and its newest entries with who wrote each. A page is fitted
  to what Ask is shown of one result before it is written — the newest
  entries first, each cut with the way to read it whole, and the way back
  to earlier entries always kept; `entry` and `from` read a long entry or
  the board's own text whole, a stretch at a time.

They answer only the owner's own asks (a key that isn't the owner's gets
an error) and show what the roster shows the asker under its vault. They
taint nothing unless what they return is someone else's words: a report
(always shown with its memory id) or an agent's board entry taints the ask
exactly as mail would, so a hand-off after it asks the owner first. A
board read is labelled with the board itself and each listed entry's own
labels, so a brief drawn from it reaches only an agent cleared for that
board. Which agents Ask may use is one rule (`agents::ask_may_not_use`:
not stopped, the charter's switch on, switched on), shared by the prompt,
the hand-off and these handles. Running work stays `delegate`. A plan
across several agents is an `action` block of type `plan`: the dashboard
opens a form where the owner picks or makes a board and edits the text,
and only the owner's "post as my entry" writes it — through the owner's
board routes, as the owner's entry (`assets/plan.js`). A new board is made
once: the text's length is checked before anything is written, and a board
made is picked at once, so a failed entry write is tried again on it. Each
agent then reports progress as its own entries on that board.

## 9. Privacy and access

### The vault

Scope `private` is the vault. It is locked by default, and while locked
every server-side read path excludes private rows with no trace that
anything was hidden (no counts, no "N hidden"). `Store::scope_guard`
produces the filter, and a test walks every read surface.

The vault is **per viewer**. An unlock belongs to whoever made it — one
signed-in browser session, one API key, or (on a node with no login) the
keyless local caller — and only that viewer's reads see private rows.
Each request runs with its viewer in a thread-local read scope
(`ReadScope`, next to the compartment filter), carried into blocking work and
spawned tasks by the daemon's `scoped.rs`; work without a viewer —
consolidation passes, sync — reads locked. While a viewer's vault is
locked it can move things into the vault but not out of it: relabels
pass over private rows and a vaulted note can't be edited.

Three rules sit above the lock state:

- Persisted artifacts and cloud LLM passes exclude private always.
- Privacy rules (`privacy_rules`) relabel matching content at ingest and
  retroactively, and outrank every other scope inference. The classifier
  may never clear a private mark.
- Some surfaces are gated wholesale while locked because their content
  could quote private material: the usage ledger and Ask traces.

### Who may call the daemon

- **Posture rule**: authentication is required exactly when a user row
  exists. Creating the admin locks the door in the same gesture.
- **Sessions**: an argon2id password and a hashed session token in an
  HttpOnly cookie for the dashboard.
- **Personal access tokens** (`api_keys`): hashed bearer tokens, in two
  kinds. An ordinary key carries scopes (`read`, `write`, `ingest`,
  `notify`, `peer`, `mcp`, `friend`, `admin`). An `admin` key and the
  paired phone's key (`read`+`ingest`+`notify`) are the owner's and
  reach everything. Any other ordinary key reaches only the routes its
  scopes are listed for in the key ceiling (`KEY_ROUTES` in http.rs,
  default-deny, matched on the router's template): `read` the record and
  `/mcp`, `write` the Desk, `ingest` device feeds and proposals, `notify`
  the bell, `peer` the sync legs. Keys, plugins, export, upgrades,
  settings, privacy, sharing, agents and Ask stay the owner's. Unlocking
  the vault and trading a key for a session need the owner too. A key
  whose only scope is `friend` (another person's key) is held to the
  friend-surface route table. What a friend may read there is their own
  grant plus the grants of any groups the owner put them in, evaluated
  one grant at a time.
  A scoped key carries grants per class (tasks, notes, memory, ask,
  capture) and reaches only a default-deny route table; it can expire,
  is rate-capped, never sees private material (it can't unlock), and
  everything it writes is attributed to it and can be undone. An agent
  can request a scoped key and the owner approves it. A **connected app**
  (ChatGPT, Claude, Claude Code, Codex, any MCP client) is an agent of
  harness `connection` that Hearthloom never runs: it calls in with one
  key bound to it, which reaches only `/mcp` (`grants.mcp_only`) and reads
  under the agent's clearance (`agents/connections.rs`). A scoped key's
  reads can be limited to **compartments** (`store/compartments.rs`): life
  areas (`area:work`, the older `grants.areas` form), sources
  (`source:substack`) and Projects (`project:<name>`, the project and the
  repos the owner put under it — named by the Project's name, which every
  node knows it by, and resolved to each node's own entities, merges
  included; a name a node doesn't hold admits nothing there, and only the
  owner renames a Project. Putting a repo under a Project is node-local,
  like the graph's edges, so elsewhere the compartment admits the
  Project's own links only — naming the repo as well clears it on every
  node), admitted as a union and never the vault. The
  filter rides in the same thread-local read scope as the viewer;
  episode reads apply all three kinds (`Store::episode_guard`), rows that
  carry only a life area (entities, notes, tasks, edges) apply the areas
  alone, and raw SQL is refused under it; Ask runs restricted (below).
- **OAuth for MCP clients** (v84, daemon `oauth.rs`, core
  `store/oauth.rs`): a node with a public https address runs a small
  OAuth 2.1 authorization server so apps that can't hold a key (ChatGPT)
  or prefer to sign in (claude.ai, Claude Code, Codex) reach `/mcp`. The
  owner registers a client for one connection's agent-bound key; its kind
  (chatgpt, claude, local, other) fixes where a sign-in may return. The
  owner approves on a consent page in their signed-in browser
  (authorization code + PKCE S256). The tokens it issues are hashed,
  node-local, stand for that key — its clearance, its stop switch — and
  reach only `/mcp`; refresh tokens rotate, and revoking the key or the
  client ends them at once. A connection keeps how it signs in
  (`sign_in`: oauth | key) in its agent's config: ChatGPT always signs in,
  Claude does wherever OAuth is on, local clients use the key unless
  asked. Making an OAuth connection makes its client at once (the owner
  gets the client's secret, never the key's), and replacing its key moves
  the clients to the new key rather than making new ones.

### Agents: clearance, labels and the flow check

Every agent has a **clearance** (v74, `store/clearance.rs`), stored beside
its policy override in `governance`, synced and journaled with it under a
stamp of its own (`clearance_at`: a clearance change and a policy edit
each win or lose by their own time, and a moved agent's clearance is
settled by the stamp it travelled with; the node it left keeps the
agent's governance row, so a change made there mid-move still syncs), and
changed only by the owner with the vault open: `memory` is `all`
(everything but the vault, what agents could read before),
`compartments` (a list, as above) or `none` (no key at all; still
orchestrated, but told only the owner's words); `talk` and `boards` name
the agents it may message and the boards it may use (empty; later phases
use them). The vault never reaches an agent at any level.

**A new agent starts with `none`** (v77): it is stored when the agent is
made, under the oldest stamp, in the same transaction (`clearance::
start_with_no_memory`), so any clearance the owner sets on any node wins
over it and the row older nodes receive says so; an agent with no
clearance stored reads as `none`, and its key is refused (never revoked).
The v77 migration kept what every agent the migrating node HOSTED could
read (`all`, or its legacy key areas as compartments), under the oldest
stamp — never an agent it knew only from the synced directory, whose host
decides (the "Ask may use" rule below), so a node that upgrades late never
widens an agent made since. An agent moves only to a node that publishes
`roles.agent_memory_opt_in` (`agents::MEMORY_OPT_IN_ROLE`): an older one
would read a missing clearance as `all` and keep that on its upgrade.

Content moving toward an agent carries a **label**, computed from the
record when asked, never stored per row: its compartments (area, source,
linked Projects), who wrote it (`episode_origin`'s writer, a note's
writer) and whether outside text reached it (the same judgement as the
taint checks, "this source is mine" included). **One function,
`flow_check(labels, clearance, channel)`, decides** whether it may reach
the agent:

- the agent's own reads — its key is bound to it (`grants.agent`), and the
  middleware enters its current clearance as the request's compartment
  filter, the set form of the same rule (`none` refuses the key; a key
  with a limit of its own reads only what both admit), resolved once per
  request; MCP checks every returned memory and entity again, under that
  same access, as a backstop. A key is taken away only for a clearance
  that reads as `none` — one this build can't read only refuses it;
- briefs — when Ask hands work on (only for a question the owner asked:
  another key's question is outside text, never the owner's words, and so
  is an earlier turn recorded before the server noted who asked —
  `ask_log.asked_by`), everything the ask read (re-derived from its
  trace, earlier turns included) is labelled and checked; a brief that
  drew on more than the agent may see is replaced by the owner's own
  words, plus — for an agent with memory — references to the memories it
  may read, looked up as the agent would read them, and the task card
  says so. The labels of what a brief carries stay on the task, every one
  of them, and the runner checks them again, read fresh, against the
  agent's clearance right before every start, so a clearance narrowed (or
  a memory moved into the vault) while the task waited still holds. What
  can't be read again then can't be in Ask's own brief: record content
  with no id (a raw query, the graph's names — a traverse, or the people
  and relations a day's view shows — a clipped result), or more
  than a task keeps labels for — such a brief is cut back at once. Nor
  can anything Ask read through a virtual-source handle (`vsearch`,
  `vfetch`, `vquery`: archived mail, the `gmail` source, HearthFS and other
  mounts, a numeric sidecar — label kind `read_in_place`; a lookup that
  failed too, since its error reaches the model and the source can write
  it), at ANY clearance, `all` included: it is read in place and its privacy is judged
  only as it is read, so a privacy rule added before dispatch couldn't
  reach a brief quoting it. The flow check refuses it on `Channel::Brief`
  (as it does `unlabeled`), and also the label an earlier build wrote for
  such a read (an `outside` label "a mounted source (…)"), so a task an
  older node made is cut back at dispatch; the card says why;
- later: messages between agents (`Channel::Message`, the sender's `talk`)
  and board entries (`Channel::Board`).

A Project compartment admits the Project's memories and those of the
Projects the owner put under it (the owner's latest word on the pair
counts across merges of either); a `contains` edge an import asserts
widens nothing, and neither does an attach recorded before v74 (whose
writer the request named) until the owner attaches it again. An attach
is recorded on the node where it was made, so another node counts it
only once the owner attaches there too.

The taint rule is unchanged; a task (and an ask) now also records the
labels of the outside text that tainted it (`taint_labels`), so a later
phase can tell trusted chains apart.

### Agents: charters, envelopes and fetching apart from acting

Every agent has a **charter** (v75, core `store/charters.rs`), the third
column of its `governance` row (synced and journaled with the policy and
clearance, but last-writer-wins by its own stamp, `charter_at` (v76), as
the clearance has `clearance_at`: a policy edit made on another node never
brings back an older charter, and moving the agent settles the charter
the bundle carries by that stamp, never by when it arrived; a stamp that
isn't a real whole-second UTC time, or lies more than a day past the
node's clock (whatever stamp the node holds), is never taken from another node,
and one held that isn't a real time or lies further ahead loses to any
taken — so no stamp leaves the owner's next change unable to win; a row
whose charter stamp is no more than a day behind the node's clock rides
every agents page outside the cursor, so a node whose clock was too far
behind to take it takes it once its clock allows; only the
owner with the vault open changes it, and only for an agent whose host
publishes `roles.agent_charters` — an older host would drop it): a one-line
`role`, a short list of `strengths`, a monthly `budget_usd` (daemon
`budget.rs` alerts at 80% and 100% for the agent's own priced runs —
`llm_usage` rows of purpose `agent` whose ref is one of its tasks; a run on
a Claude subscription, recorded at $0 as `subscription:<model>`, counts
there at its API-equivalent cost, the same tokens priced for `<model>` by
the same table (`budget::agent_spend`, an estimate from what the run
reported — no endpoint or credential is read), shown apart on the Agents
page as "estimated (subscription)"; the Spend page and the node's own
budget still count it as $0 — and,
with `pause_at_budget` on, holds its queued tasks), the `read_commands`
that count as reading for a Claude Code, Codex or Antigravity agent, and `ask_may_use`. Ask may
hand work only to agents whose switch is on: `agents::propose_with`
refuses a delegate that names another with a task card and a denied
dispatch approval, picks only among usable agents otherwise, and Ask's
system prompt lists only those, each with its role and strengths (built
once per ask, so the cached block stays byte-stable within it). The v75
migration switched the switch on for every agent the migrating node
hosted — never one it knew only from the synced directory, since a node
upgrading after the agent's host can't tell whether the agent was made
since; the host's own migration decides. New ones start without it.

A Claude Code agent is governed by the **environment** it runs in, not by
tool names. Its node-local **envelope** (daemon `agents/envelope.rs`,
kept in the agent's config and carried when it moves — checked again by
the node it lands on, against that node's data home, which refuses the
move when it can't hold there or can't be read as an envelope) names the
network
(`none` | `allowlist` of hosts | `open`), the folders it may write beside
its working folder (never Hearthloom's data folder, nor a path that leads
into it or holds it through a link — checked when saved, and again when a
run starts, so one swapped for a link since is never handed to the
sandbox), the node's run secrets its runs get (sealed as
`HEARTHLOOM_RUN_SECRET_<NAME>`, handed over as `<NAME>`; none by default)
and whether Claude Code's sandbox is on. The bridge enforces it with
Claude Code's own mechanisms: a per-run `--settings` file (sandbox on or
off, `autoAllowBashIfSandboxed: false` so a sandboxed command still asks
Hearthloom, `allowUnsandboxedCommands: false`, the writable paths and
allowed hosts, deny rules for WebFetch/WebSearch with the network shut and
for the folder's own settings files — never an allow rule), beside the
unchanged `--setting-sources project --strict-mcp-config
--permission-prompt-tool …`, and an environment of
`child_env::inherited()` plus exactly the named secrets.

An agent **moves** only to a node that publishes `roles.agent_charters`
in the synced node list (`agents::move_refusal`; the receiver names
itself — `/v1/peer/pubkey` answers with its node id, and a node asking for
an agent sends its own): an older build would drop the envelope and the
charter, run the agent unconfined, and on its later upgrade let Ask use
it. The receiver settles everything that can fail — the envelope's check,
the sealed secrets, the clearance and charter — before it installs the
agent, and undoes the install if a later step fails, so a failed move
leaves the agent only where it was.

A `Bash` call is **judged against the envelope**: read as plain words
(no metacharacter, pipe, chaining or substitution — core
`plain_command_words`), one of the charter's read commands that crosses
nothing is `read` — matched as the whole command, word for word, never as
a prefix: a word past an entry can make a reading command write (an
option, `git log --output=F`; an output file, `uniq in out`; a name a
subcommand creates, `git branch x`; a script, `sed -n 'w F'`), and only
the program knows which; anything
else is `files`, plus `web` when it could reach a host the envelope doesn't
allow, plus `other` when it asks to leave the sandbox, decided under the
strictest (`decide_all`). Nothing is judged more loosely than plain `files`
unless the owner named it as reading. A write tool (`Write`, `Edit`…),
which no sandbox holds, aimed outside the working folder and the write
paths (links resolved; folders still to be made — in the path written or
in an allowed path — are judged by the nearest that exists) is decided as
`other` too. What the platform can't
hold counts as unenforced: with the sandbox off, unavailable (Linux
without bubblewrap and socat), or widened by the working folder's own
Claude Code settings, every command but a read command is `web` under
`none`/`allowlist` —
Hearthloom can't tell which programs stay off the network. The Agents page
says so in plain words. A running task is judged by what its process was
started with: the bridge records the run's envelope and what held
(`envelope::launch`), and a call counts as held only where both that run
and the envelope as it is now hold it — an envelope changed mid-run never
makes the process look more confined than it is.

**The fetch envelope** is the first step of separating fetching from
acting. A task with `preset = fetch` runs with the network as its agent's
envelope says, no secrets, no record key, in a scratch folder of its own
(`<home>/agents/scratch/<task>`) that is its only writable place — a
write tool aimed elsewhere is refused before any policy, and its commands
are held there by Claude Code's sandbox, always on for a fetch: a fetch
doesn't start where the sandbox can't hold it, and a command it runs while
nothing holds it is refused. The sandbox also leaves Claude Code's
per-user temp folder writable, so a fetch's run gets `TMPDIR` and
`CLAUDE_CODE_TMPDIR` set to its scratch folder and its settings deny the
system's shared temp folders (`envelope::fetch_temp`). Of what Hearthloom
holds it **reads** only its scratch folder: the data folder around it
holds the record, every other run's MCP config (with that agent's record
key) and other fetches' folders, so its settings turn on Claude Code's
read block — its file tools refuse reads outside its working folder, and
its sandboxed commands lose the home folder and the other roots of the
account's files, credentials included — and its sandbox deny reading the
data folder save the scratch folder (`envelope::fetch_reads`); it never
starts where that block doesn't reach its commands (a start folder whose
path, as written or where its links lead, holds `*`, `?` or `[`), and
every call that names a path outside it — Read, Glob, Grep, LS, through a
link or `..` — is refused before any policy. Its output is
stored on the task as data with labels (`output_labels`: outside text,
plus whatever its brief carried). The owner can chain one fetch task into
one acting task (`POST /v1/agents/chain`, `agents/chain.rs`): the acting
task waits, then its brief gets the output quoted inside `<fetched>`
(defused by `fence::outside`) only if `flow_check` lets those labels —
read again from the record where and when it is handed on, as dispatch
reads a brief's — reach its agent, else the owner's words alone; told the
output, it is tainted by
it, so `decide` asks before it runs and before each action. The taint
rule is not relaxed; the labels are recorded for a later, separately
reviewed step. Every node of the owner's seen in the last 30 days must
publish `roles.agent_presets` — the agents' hosts and the hub the tasks
pass through, since an older hub keeps only the columns its build knows
and the fetch task would reach its host as an ordinary one. The node this
one syncs through counts however long ago it was last seen (an older hub
announced itself only when it started): each sync asks it which node it
is, and one not asked yet or that gives no id counts as older. A chain is
refused until then; a fetch or chained task already queued waits ("for
nodes to upgrade") rather than run without its preset.
- **The browser rule**: cross-origin access (CORS) is granted only to
  requests carrying a bearer key. A keyless request that a page on
  another site made (`Sec-Fetch-Site`, or a foreign `Origin`) is refused
  on every API path, and a node with no login answers keyless calls only
  at its dashboard address — loopback, or the host of
  `HEARTHLOOM_DASHBOARD_URL` — so a web page can't act as the owner and
  DNS rebinding finds nothing. The one exception is the sign-in, which
  accepts a hosting provisioner's issuer token from another site (its
  "Open" button is a form POST from its own site); a password from
  another site is still refused.
- **Provisioner control plane**: an HMAC-authenticated channel above all
  tokens, used by the hosting service, with a killswitch. Export and
  vault access always survive the killswitch so a user can take their
  data.

### Agents: standing orders and procedures

The dashboard reviews procedures through `GET /v1/orders/{id}/procedure`
(owner + vault, as for approval), naming an exact commit and optionally a
changed-file index. It reads committed blobs and per-file diffs with the
existing git confinement and deadlines. First approval shows whole files.
Content and filenames reveal unseen characters; unavailable or unopened
files are named before approval. Stored action inputs marked clipped are
decline-only in both the page and the store's decision operation.

A **standing order** (v78; core `store/orders.rs`, daemon
`agents/orders.rs`) is work an agent does without the user asking each
time: an agent, the user's objective and what to report (their own
words), a schedule (daily at a time in a named time zone, weekly on a day,
every N hours — counted from the epoch, so every node computes the same
slots) and/or a trigger, an optional procedure, and an enabled flag. The
`orders` table is operational state: mirrored with last-writer-wins by
`updated_at` (which only the user's edits move — the scheduler never
writes the row), journaled with full post-images, deleted across nodes by
the journal's tombstone (stamped never before the row's own stamp). Only
the user with the vault open makes, changes or deletes one (`/v1/orders`,
owner-only, off the ember read list, in no key table).

**Each run is an agent task** (`agent_tasks.order_id`, `order_slot` =
`<kind>@<time>`: scheduled, trigger, now, fix, inputs) whose id is derived
from the order, the kind and the time (`order_task_id`), inserted only if
absent — two nodes that fire one slot converge on one row. It is handed
over exactly as Ask's delegate is (`agents::hand_over` → `dispatch` →
`decide_all`): the agent's policy, the taint rule, its clearance (the
brief is the order's words, and trigger ids only where the flow check
admits each; the runner checks the brief's labels again before every
start), its charter (a budget pause holds the order) and its envelope.
"Ask may use" doesn't apply.

**One node runs an order: its host.** An order records the node it was
last switched on on (made on, resumed, given to another agent — `host`,
with `resumed_at`), and it can be switched on only on the node where its
agent lives and the synced agent directory names as the agent's host. A
run is made (`Store::create_order_task`) and started
(`Store::start_agent_task`) only while the order stands for that node —
on, its agent's, its host that node, the directory there naming it — and
each is checked in the same store operation as the write, so nothing that
switches the order off can pass it. Every version of the order names one
host, so no combination of synced copies makes two nodes fire it.
Switching an order off (a pause, a delete, another agent, a move) cancels
its runs that haven't started; a resume starts fresh — no slot from before
it runs, and each run keeps the generation of the order it was made in
(`agent_tasks.order_gen`: the host and `resumed_at`, read when the run is
made; every switch-on stamps the switching node's clock, past every one
that host gave the order before — kept node-local — so a return to an
earlier host is a generation of its own, and never past another host's
stamp, whose clock may run ahead and would hold the schedule back), so a
run made in
another — by an earlier host whose clock runs ahead, or in the same
second — never starts and never counts as the order's open run.

**The scheduler** (`orders::tick`, on the runner's tick at most every 20
seconds, on a blocking thread) fires an order only on its host —
elsewhere the order waits and says so, and a node that sees the host
gone quiet escalates the missed run. Its anchor is the last slot fired,
read from the synced runs, or when the order was last switched on: only
the latest slot at or before now that is past it is due, so a node that
was down runs a missed slot once. An order never stacks a run behind an
open one, of any kind (scheduled, trigger, "run now", "inputs changed", a
fix): one rule (`open_runs_sql`) read in the store operation that makes a
run — none is made while one is open — and in the one that starts it — a
run that arrived from another node beside an open one is cancelled. Where
agents live is read once per tick (and once per list of the orders'
views, `orders::Hosts`), never once per order. Triggers fire at most once per interval and carry ids only: new
memories of a source (found by a node-local rowid position, never a scan
of the source; private and superseded ones never, and only those the
agent's clearance admits), a notification from a named origin whose key
starts with a prefix, or a bus topic this node publishes (heard by a local
listener). What each run was started with is the order's consumed list
(`order_consumed`: `episode:<id>`, `notice:<id>@<ts>` — a notification
raised again is a new event; written in the same transaction as the run,
carried when the agent moves; a memory's kept for good — an episode
trigger looks at every memory that arrives, however long a node was out
of touch — and a notification's 90 days, past which none is looked at), and every look leaves it out,
however many runs ago. The node-local mark (`orders::TriggerMark`) only
says where to look next — since when (the last switch-on: a resume starts
it afresh), the last memory looked at, the topic last seen — so with no
mark it watches from when the order was switched on (the start is looked
for from the end a batch at a time, the store lock let go between
batches), and a lost mark hands nothing on twice. The mark never moves past
a memory a look wasn't shown: a look cut by its limit stops at the last
memory it returned, and one with more to hand on than a run takes stops
before the first it left for the next run. No trigger names what every
agent run raises itself — notifications from `system:governance` or
`system:orders`, the topics `operational.changed` and
`notification.created` — or a run would start itself (or two orders each
other) for ever; one saved before never fires and says why, and an edit
that leaves its order off (a pause) keeps it as it is — it is never
switched on again with it.

An edit of an order is read, compared and written in one transaction and
is refused when the order changed since the look it was made from (a
pause, a move's pause, a peer's change — compared as the whole row, since
a peer's change can carry the same stamp), never written over it.

**A move pauses the agent's orders.** `agents::pack` — for a push or a
pull alike — first records the bundle as out (node-local) and has this
node's directory entry say the agent is leaving, so no task of it starts
here from then (`start_agent_task` reads that node-local record as it
starts any task, a standing order's run or not — a live copy of this
node's entry a peer sends back under the same stamp can turn the
directory live again, never the record); then
it switches every order of the agent off (journaled, its stamp moved, so
the pause reaches every node) and cancels their runs that haven't
started, in one store operation that refuses while a task of the agent is
running (a run in flight finishes where it started, before the move, and
the agent stays) — so no start slips in between that check and the move. The
bundle carries the agent, its sealed secrets, its clearance and charter
with their stamps, and what its orders consumed — no runs, no positions,
no hold. `unpack` pauses the orders it holds there too, before the agent
lives there. The orders run again only once the owner resumes them on
the node the agent landed on, which becomes their host. A node names
itself an agent's host only by making it or taking it, or when the other
node definitely refused its move and no other bundle of it this node
handed out is still out (`keep_after_refusal`: each bundle carries a
`move_id`, kept here until the agent is taken back — forgetting it once
it landed elsewhere keeps them, so no task of it queued here starts while
this node's directory still names it — a pull's
answer lost on its way can still be installed there, so the refusal of a
push alone never names this node again while one is out; and while one
is out, every other bundle goes to the same node, named by its public
key) — never by a
restart, a rename or an edit (`publish_agent_here` writes only over this
node's own live entry). Each bundle also names the stay it ends (`after`:
the move that brought the agent to the node that packed it), and a node
refuses a bundle of a stay it already took the agent from (`Stays`, every
stay kept), so of the bundles one stay hands out — all to one node — only
one lands: one arriving late, after the agent came back to the node that
packed it, is refused. Installs take turns, and the stay is recorded as
taken in the same transaction as the entry naming the node host, so a
node that stopped part-way took nothing and a fresh bundle still lands. A tie
of the directory's whole-second stamps
settles to the live entry, then the greater node id. The runner starts
tasks only of agents the directory names here, so a copy left behind by a
lost answer starts nothing.

**One start per task**: `start_agent_task` moves only a queued task to
running, so a second start of it does nothing; it keeps the harness the
run starts on (`procedure` for a procedure), as "this source is mine"
reads it.

**Reports** are the agent's memories (`record_outcome`): an `agent_task`
episode, trust `agent`, written by `agent:<name>`, its origin naming the
run (whose labels — `output_labels` — say what it carried), filed in the
agent's compartment (`agents::report_place`: the first life area its
clearance names, linked to the Projects it names) — by the clearance the
run STARTED under, never the one held at its end: a run whose clearance
changed while it ran (or can't be told) files its report in the vault,
which no agent reaches, since filed by the narrower clearance its area
would let that area's agents read what the run read under the wider. Every compartment
clearance also holds the agent's OWN reports (`CompartmentFilter::
with_own_reports`, both twins: source `agent`, the recorded origin naming
one of its tasks — `ContentLabel::report_of` — whose run started under
the clearance the agent holds now: each run records which clearance when
it starts — the stamp its memory last changed under and a hash of its
memory level and compartments in canonical form (`clearance_identity`; the
talk list and boards aren't part of it, so changing them leaves running
tasks under the clearance they started with),
`agent_tasks.clearance_at`, read as `report_clearance_at` — admitted when
it is the one held now or one stamped later), so an agent
cleared for sources alone reads its reports back, another agent never
does, and a report written under a wider clearance stays out once the
owner narrows it — also when the host started the run after the
narrowing but before it heard of it, and when two nodes stored different
clearances under the same second's stamp. Only runs Hearthloom
starts (status `running`, so `started_at`) open the agent-task windows
"this source is mine" reads; an order as a whole never does.

**Escalations** — a run that failed or timed out, one waiting for the
user past two hours, a missed run, a procedure whose approved commit can't
be run — raise one
notification per order, kind and day (`order:<id>:<kind>:<day>`, origin
`system:orders`; never raised twice on a node, merged across nodes by the
notification exchange's unique key), and the Desk shows the order as a
card.

A **procedure** (`agents/procedure.rs`) is recurring work turned into
code the agent maintains: an executable script of the git repository in
a Claude Code agent's working folder, run by the daemon with no model
call. WHAT RUNS IS THE APPROVED COMMIT, READ FROM GIT, never the folder's
files (`procedure::export`): each run fetches that one commit from the
folder's repository (`git fetch --depth=1`) into a fresh object store in
a folder of the run's own — the receiving side hashes every object, so an
object rewritten in the folder's store under the approved id can't arrive
— with replacement objects and grafts off (`git replace` could make the
approved id read as another commit), writes its files out raw
(`ls-tree` and `cat-file --batch`: never a checkout or `git archive`,
which run filters the folder's config names; no path or link out of the
commit — each link's whole chain followed through the commit's own links,
never on disk, going on only through names the commit spells exactly as
it does (a case-insensitive disk takes `D/UP` as the link `d/up`), each
link's folder reached through no link, and what was written read back so
two names a disk takes as one refuse it — no submodule, bounded in files
and bytes) and runs the script from there. Its files and their folders
are read-only for the run, to the script too (it writes in its temp
folder and the working folder): a write that reaches them — through a
link swapped after the decision that let it run — is refused by the
system. Root passes those read-only bits (and the agents a root daemon
starts run as root), so a procedure never runs where the daemon runs as
root: the run is refused and escalated. Cleanup unseals the run folder
through descriptors and stops at a link, never following one a leftover
process swapped in. That run folder is its own for the whole run: a write
tool of any other run aimed into it (or where Hearthloom can't tell —
where it lands is walked in a child process, `envelope::written_at`, as
the path may pass through a mount that never answers, and so is every
root it is compared with, `envelope::root_at`; folders that exist are
named as the disk names them, so a case-insensitive disk's spelling can't
pass for another folder) is
refused before any policy, and every sandbox — Claude Code's and other
procedures' — denies the run folders but its own; a process outside every
sandbox can write whatever the account can, and only the decision that let
it run stands in its way (an unenforced procedure is `other`, an
unsandboxed command is judged as unheld; both ask by default). An edit in the working folder — by an agent or anyone — therefore
changes nothing that runs, and nothing guards the working tree. A commit
that can't be read refuses the run and waits for the user to approve one;
a new commit runs only once approved, after the user saw the files and
line counts it changes (never content). Every git call has a deadline (a
child process, `child_env::run_within`) and runs after `mount_alive` says
the folder answers. The process starts from `child_env::inherited()` plus
exactly the envelope's run secrets, in its run folder's read-only copy of
the commit (`HEARTHLOOM_WORKDIR` names the working folder, which it may
write in), with its own temp
folder, a time limit and bounded output — the limit covers the output
too, and its output is read only until the deadline. Nothing it starts
outlives the run: it starts in a session of its own (a new process group
with no controlling terminal), and that group is killed at every end — a
stop, the deadline, and a script that exited leaving a child behind with
its output closed (bubblewrap gets no `--new-session`, which would move the
script into a group of its own the kill misses). The runner's backstop
for runs that never came back fails a procedure only past the longest a
procedure's run can last, never by its agent's time limit. The folder's
own `.claude/settings.json` (whether it widens Claude Code's sandbox) is
read in a child process given two seconds (`child_env::run_within`, as
`mount_alive` probes a mount), without following a link
(`envelope::folder_settings`: anything but a plain file in a real
`.claude` folder, or a read that doesn't finish — `.claude` can be a mount
of its own — counts as widening the sandbox).
Writes and the network are held by the platform sandbox the bridge's runs
rely on — `sandbox-exec` with a write-only-inside profile on macOS,
bubblewrap on Linux (whose arguments read nothing in the working folder:
`--ro-bind-try` binds its settings if they're there; the envelope's write
paths are probed with `mount_alive` first, off the runtime) — when the
envelope's sandbox is on and possible here
and its network is `none` or `open`. Anything else (an allowlist needs a
proxy only Claude Code brings) is UNENFORCED: the order and the run's card
say so, and the run is decided as `other`, which asks by default. A run
whose envelope holds less when it starts than when it was decided doesn't
start. Stdout is the report (JSON kept structured), with the values of its
secrets taken out; it counts as outside text unless the run was HELD to no
network (the network `none` and enforced — decided as `files` alone). A
network of `none` that nothing held could have fetched anything. A failure (non-zero exit, timeout, output that began as JSON and
isn't) wakes the agent: an agent run of the order is proposed for the same
slot whose brief carries the exit code and the last lines of stderr inside
a defused `<procedure-output>` fence — only when the flow check lets the
failure's memory reach the agent (else the exit code and the user's words),
cut from its start to fit what the task keeps (`ORDER_BRIEF_CHARS`) so the
fence and the ask always survive — asking for a fix on a branch, which
comes back as a commit to approve.

Later phases build on this: orders that message another agent or a live
Claude Code session go through `Channel::Message` and `Channel::Board`
(both now built — next section); a supervision view reads the same runs
and states.

### Agents: recipes and acceptance checks

An agent recipe (schema v82) is a template the owner keeps as a note of
its own kind: a `---recipe` block of fields, the action classes the work
asks for, the agent it suits, checks and a suggested schedule, then the
objective with `{{field}}` placeholders (core `recipe.rs` parses and fills
it, purely). Filling one in gives a draft — the agent chosen and why, the
brief as it will read, each class with the agent's policy's answer — and
nothing more; running it makes a task through `dispatch` or a standing
order through the orders' own checks, exactly as if the owner had written
it. A task's acceptance checks (a file its run must leave, questions for
the owner) are frozen when it is made — copied from its order for each
run — and answered after the run: the files by the node that ran it, the
questions by the owner (store `checks.rs`, daemon `agents/checks.rs`).
The checks list includes all finished tasks still awaiting an owner answer,
not just the recent-results window, with the same viewer privacy filter.
Answers merge across nodes; a failed check notifies and escalates an
order like a failed run.

### Agents: Antigravity, over the Agent Client Protocol

An Antigravity agent runs as `agy acp`, started per run from a vetted,
pinned install (daemon `agents/agy.rs`), with Hearthloom as its client. The
conversation (`agents/acp.rs`) is the protocol's: hello, one session in the
mode that asks, one prompt, the turn to its end. Who decides during the turn
is a `Guard`; Antigravity's is in `agents/agy_app.rs`.

Each run has a folder of its own, gone with it: the settings folder
(`--gemini-dir`) made from the agent's envelope (`agents/agy_profile.rs`), an
empty folder the session starts in, a temp folder, and the hook with its key
and socket. The project is opened by rules, never as a workspace, so its
hooks and settings aren't loaded.

Two keys open every tool call. Antigravity runs Hearthloom's hook before
it; the hook hands the call to the daemon, which decides it through
`tool_permission`. Antigravity then asks over the protocol, and the yes goes
only to the call the hook just passed, once. A hook that fails is therefore a
no. Antigravity reads and changes files itself, outside the sandbox: where
each one really is, is judged at the hook and again before the yes, and a
change is looked at once it is written.

The record and the tool bridge are handed over with keys of the run's own
(`agents/run_keys.rs`), each good for one address and revoked at every end.

`agents/acp.rs` also keeps a plain way, for a harness that has nothing
beside the protocol: decided by what its requests say, tainted from the
start. Nothing in the catalog uses it now.

### Agents: Codex, run directly

A Codex agent runs as `codex app-server`, started per run from the vetted,
pinned install (daemon `agents/codex.rs`) and spoken to over stdio
(`agents/codex_app.rs`). Its envelope becomes a Codex permission profile
(`agents/codex_profile.rs`): the whole disk denied, then only what the run
needs opened, so Codex's own sandbox holds every command. The thread is
untrusted, which makes Codex ask before each command, file change and tool
call; each goes through `tool_permission`, and the thread's reported
settings are checked before the task is sent and whenever they change. The
record and the tool bridge are handed over in the thread's start, never in
an argument, a variable or a file. The process side (starting, reading
lines, the stop and the deadline, ending all it started, also when the run
is dropped) is `agents/stdio.rs`, shared with Antigravity's runner.

An approved change of files is written outside that sandbox, so the yes is
for where each file lands, links resolved: the landings are kept with the
judgement the card shows, worked out again after the owner answers, and
anything different is refused. Antigravity's edits go the same way. Every
run, whatever its harness, is held to its folders where they led when it
started (`envelope::Launched`).

### Agents: tool servers and skills in runs

A Claude Code run can be handed tool servers and skills, a Codex or
Antigravity run tool servers (daemon `agents/tools.rs`). A tool server is an MCP server the owner registers
(a node-local setting) and grants to an agent; the grant keeps the tool
list the owner saw and its digest (in the agent's config, `bridge`,
beside the envelope). The daemon starts each server for a run as a
process of its own — a clean environment, a session of its own, the
macOS or Linux sandbox where available — and offers the run one MCP
server, `hearthloom_tools` at `/mcp/tools`, behind the task's token.
Every call there goes through `tool_permission` (the stop switch, limits,
policy, taint rule, the owner's approval) under the classes declared for
the server; the result is fenced and taints the task before it is
returned. Adopted ember skills granted to the agent are copied, checked
against the adopted digest, into a plugin folder for the run
(`--plugin-dir`); a publisher's skill taints the task when the run
starts.

### Agents: coordination — messages, talk lists and boards

Agents never talk to each other directly (v79; core
`store/coordination.rs` stores, daemon `agents/coordination.rs` decides).
Every agent, however it runs — a bridge Hearthloom drives (push mode) or
an agent that checks in with its key (pull mode; later, Claude Code
sessions) — uses one fixed tool set beside the five memory tools: `inbox`
(list, read, acknowledge), `send`, and `board` (read, add, update_section,
propose_post). Modes are parameters. A key sees only what its agent's
clearance allows — `send` with a non-empty talk list, `board` with a named
board it may use, none of them for a key that isn't an agent's — and a
hidden tool is refused when called. Everything these tools read is read
under the request's access (the agent's clearance and any limit of the
key's own).

```
agent key ──/mcp──▶ coordination::call
                      │  the writer = the key's agent (never the call's words)
                      ├─ talk list (clearance.talk)       ─▶ refused, recorded
                      ├─ flow_check(labels, recipient,    ─▶ refused, recorded
                      │             Channel::Message)
                      └─ decide(policy, communicate | write_record, taint)
                             ├─ auto  ─▶ sent / live        (a board write is
                             ├─ ask   ─▶ held for the owner   write_record however
                             └─ never ─▶ refused              it arrives)
reader ──inbox / board──▶ labels read again ─▶ flow_check ─▶ shown (fenced) + taint
                                   │                      └▶ withheld, saying why
                                   └─ boards read ─▶ recorded on its running tasks
                                                     (BOARD_WORDS: what it writes next
                                                      reaches only the board's readers)
```

- **What the owner told an agent** (`agent_guidance`, v91; daemon
  `agents/memory.rs`): a row per thing said, in the owner's words, with when
  and where. It is on the operational mirror (LWW by `updated_at`), so what is
  said on two nodes at once is all kept; changing one is a new row that
  replaces the old, and taking one back is a state, not a delete.

```
owner + vault open, or ─▶ agent_guidance ─▶ mirrored to every node
in the agent's channel
                                            │ read as each run starts
stored brief + inbox ─▶ <from_the_owner> ─▶ <your_report> ─▶ the harness
                         what it is for,  └─▶ agent_tasks.told = {n, newest}
                         then what it was told
```

  The section is never stored with the job and carries no labels. Fetch runs
  and procedures get none. Nothing that decides access reads the table.
- **What agents tell the owner** (`agent_log`, v88): a line per moment of a
  run, written by the transaction that changes its status, plus an agent's
  own capped notes. It syncs on `/v1/sync/agent_log` (LWW by `updated_at`,
  relay stamp) and is deleted by age on every node alike.
- **Messaging channels** (`channels`, `channel_outbox`, v89; daemon
  `channels/`): the owner's own Slack, for those lines. A provider is an
  `Adapter` (who the tokens are, who can read a place, send one message, was
  it sent); everything else is shared. One node, the host, holds the tokens
  in `<home>/channels/<id>.sealed` and sends:

```
agent_log ─▶ channel_outbox row ─▶ still allowed? ─▶ only owner + bot there? ─▶ send
 (one a       (waiting; no words)   agent_log::shown    asked of Slack, kept     │
  moment)          ▲                 under the channel's   2 minutes             ├─ sent
                   │                 clearance: words,                           ├─ refused ─▶ failed, why
                   └── wait ◀── Retry-After, quiet hours, ◀── no answer ◀────────┘
                                backoff, up to 24 h      (looked for by its key first)
```

  Both tables sync on `/v1/sync/channels`, so every node shows what became of
  a line. The words are never in the outbox: they are read again as they are
  sent.

  What the owner writes there is answered once they turn that on (v90;
  `channel_asks`, the host's alone), by Ask under the channel's clearance. In a
  place that is one agent's own it is answered as that agent (v91;
  `channels/ask/persona.rs`), which doesn't run for it:

```
owner's message ─▶ taken once ─▶ only owner + bot there? ─▶ whose place is it?
                                                              │
      ┌── nobody's: the direct messages, a thread of the bot's┤
      ▼                                                       ▼ one agent's own
  restricted ask                              "remember …", keep, forget, undo ─▶ agent_guidance
  reads what the channel may                  anything else: a restricted ask as that agent
      │                                       reads what the channel AND the agent may
      │                                       (its own jobs: what the channel may)
      │                                          ├─ told it something ─▶ agent_guidance
      │                                          └─ asked it for work ─▶ agent_tasks, held for the OK
      ▼                                          ▼
      everything read is asked about again ─▶ the answer, then what Hearthloom did of it
```
- **Messages** (`agent_messages`): a server-named sender (`agent:<id>`,
  `owner`, `system:<what>`), one recipient (an agent or `owner`), a thread,
  a bounded body, the labels it carries, sent/held/refused (with why), read
  and acknowledged stamps. They sync on `/v1/sync/messages` (LWW by
  `updated_at`, paged by the relay stamp — but read, acknowledged, filed
  and trimmed only ever move one way and are merged from both copies,
  `merge_for_good`, so a tie of whole-second stamps never undoes one); a
  refusal is recorded like a send, and reads, acknowledgements and trims
  land in the mutations log under who made them. A held message the owner
  approves is checked again as a message (the sender's talk list and the
  recipient's clearance as they are now). An agent's words carry the
  clearance it wrote under (`ContentLabel::agent_wrote`; not known while a
  task it runs started under another one) and its tasks' labels — the
  outside text that tainted them and every board they read or their
  briefs carry (`BOARD_WORDS`, which reach only readers cleared for that
  board, and file a summary or a report in the vault — the report by the
  task as stored when it is filed); a
  compartment-limited reader takes them only from a writer cleared for no
  more than it. Reading one taints the reader's running tasks (unless that
  task wrote it while it was its agent's only task — the tasks share one
  key, so words written while two ran are no one task's), and each is
  checked again as it is read, the reader's own earlier ones included. A
  push-mode
  run's brief gets references (ids and senders) to its unread messages; a
  pull-mode agent reads its inbox when it checks in. A message can settle
  its thread; a pass files settled threads in the record as the agents'
  words (source `coordination`, trust `agent`) — in the vault unless every
  reader of the target area could have read all of it; a thread that
  settles again is filed in full under `#r<n>` (`coordination` is a
  revisioned source; the messages and the revision are read together),
  putting the earlier summary behind it, and a thread is due again
  whenever the summary its settling messages would get isn't stored (two
  nodes apart can file different settlings under one revision) and no
  message names it as filed (then another node filed it, and it is awaited
  on the episode leg, never rebuilt from messages trimmed since — checked
  again when the thread is read for filing); one thread
  that fails holds up no other — and trims messages after 30 days.
- **Talk lists** are the clearance's `talk` (agents, and `owner`), owner +
  vault to change, synced and journaled with the clearance on the agents
  leg.
- **Boards** are notes of kind `board` with a name and ONE compartment
  (`notes_index.board`, `.compartment`). An agent sees one only when its
  clearance's `boards` names it and it is cleared for that compartment
  (`board_check`). The file is the owner's text — agents never rewrite it,
  so the "an agent's edit makes the note agent-written" rule never reaches
  a board. Entries (`board_entries`: entry, section, proposal) each keep
  their writer and ride the notes mirror and the journal; readers page a
  board's entries newest first, filtered before the limit
  (`board_entries_page`) — the owner's Notes view and `board show
  --before` page back, and say when a held entry is on an earlier page;
  a board's search index (`notes_fts`) holds its
  newest live entries one a line, each
  naming its writer (an entry drawn from a memory, note or entity only by
  its writer: that memory can move into the vault after the index is
  written; every board's index is written again when the daemon starts,
  and one that can't be is taken out of the index);
  a board's snapshot holds only the owner's words (filed once
  per state — its version and all the owner's entries — so a new owner entry,
  however stamped, makes it due again); trimming (by the owner, or when
  the board is archived) files the log in the record as the agents' words
  — never a held entry, and never one changed since the trim read it
  (`trim_round` empties only rows as they were read, each round's memory
  named by what it files; the cutoff is read as an instant, `trim_cutoff`).
  Both land in the vault, and the note routes and raw SQL show boards to
  the owner alone (`note_guard`, `BOARDS_HIDDEN_SHADOW_VIEWS`): a board
  reaches others only through the board.
  `propose_post` is a marked entry the owner acts on; Hearthloom posts
  nothing.

### Agents: the to-do list, a task's note and suggested work

The Desk's list, `hearthloom task` and the MCP tool `tasks` are one list, and
the place where agents are asked for work (daemon `agents/handoff.rs`).

- **A line and a note** (core `store/task_note.rs`). A task's line is its
  description, at most 120 characters. Anything longer is an ordinary note that
  `tasks.linked_note` names. One splitter turns words into the two, for every
  door a task comes through: the routes, MCP, the shell, capture, suggestions, a
  friend's task. A longer row from before is not rewritten: its first sentence
  is shown as its line and the rest as its note, until the first change. What a
  caller may see and change of either is `task_words.rs`'s to say: a key that may
  not read notes is told of none.
- **The note goes along** (core and daemon `given_note.rs`). Given to an agent,
  a task takes its note with it, even to one that may read nothing of the record:
  the owner chose to send it. It gives that agent no other read of the note.

```
the owner gives it ─▶ the note read once ─▶ the job's brief: <the_task_note>
(saw it, or wrote it:     not in the vault      + a label, given_note, by its id
 no taint; else tainted                                     │ right before the run
 and held)                                                  ▼
                                  put away or deleted since? the note is taken out,
                                  the task still goes
```

  Nothing else keeps a copy of its words. A connected app has no brief: its row
  names the note, and the text is read from the record when the app asks.
- **Suggested work** (v92; daemon `agents/suggested.rs`). An agent, an app or a
  program can write down work one of the owner's agents could do. It is kept with
  the tasks agents make (`agent_todos`, the agent's name in `suggests`), is on
  nobody's list, and waits under "Needs your decision" as one line: who would do
  what.

```
propose_memory (assignment) ─┐             ┌─ Start ───▶ the owner's task, given as any other
tasks add, for_agent ────────┤             ├─ Change ──▶ the same, in the owner's words or to
POST /v1/tasks/proposals ────┼─▶ it waits ─┤             another agent; or theirs to do
task propose ────────────────┘             └─ Dismiss ─▶ nothing
```

  Whoever suggests it is never told whether there is such an agent. What the card
  doesn't show has to be opened before it can start: the page sends back the
  digest of what it showed. The agent's own rules then apply as to any task. What
  waited among the proposed memories before v92 was moved here.

### Agents: supervision — the roster, the digest and the stop switch

The owner's view over every agent, and the brake (v80; core
`store/supervision.rs` stores, daemon `agents/supervision.rs` acts).

- **The stop** is part of the agent's governance row (`governance.stop`,
  JSON `{stopped, why, by}`), beside its policy, clearance and charter,
  synced on the agents leg and journaled with them, last-writer-wins by
  its own stamp (`stop_at`; a tie goes to the stop; a row with no stop —
  an older node's — leaves it as it is). Only the owner throws it, and
  never needs the vault for a stop; a start needs the vault open.

```
owner ──/v1/agents/stop──▶ agent_stop_set (one transaction)
                            ├─ stop stored (own stamp)
                            ├─ every unfinished task ─▶ cancelled ─▶ its bridge kills the run's
                            │                      process group (procedures, Claude Code) or
                            │                      drops its request (Hermes, OpenClaw)
                            ├─ approvals waiting on them ─▶ denied
                            └─ standing orders ─▶ paused (journaled)
then, everywhere the stop is known:
  start_agent_task ─▶ cancelled      ORDER_STANDS ─▶ no run
  Ask / dispatch   ─▶ refused        its key ─▶ refused at the door (not revoked)
  approvals        ─▶ refused        messages to it ─▶ wait in its inbox
the host, on its next tick after the agents leg ─▶ supervision::enforce
                            (open tasks cancelled, orders still on paused,
                             every callback token of its runs taken back)
a move ─▶ the bundle carries the stop with its stamp ─▶ installed stopped
```

  Each run of a procedure or of Claude Code leads a process session of its
  own, so a stop ends everything it started — its group signalled while
  the run's process is ended but not yet waited on, never after (its pid,
  and the group's id, are free then). The runner enforces stops on every
  turn and never waits on the envelope refresh, which runs in the
  background. Hermes and OpenClaw run a
  turn they were handed on their own: the stop drops Hearthloom's request
  and refuses what they route back or report, and says that a turn
  already there may run on. A node that doesn't publish `roles.agent_stop`
  is never handed an agent (the move rule); the roster says when one hosts
  an agent. Starting it again leaves its orders paused until the owner
  resumes them.
- **The roster** (`GET /v1/agents/roster`, the Agents page's "at a
  glance", `hearthloom agents roster`): one card per agent wherever it
  lives — harness, host and whether it is live, the stop and why, its
  standing orders' states and next runs, its last report, every running
  task and a page of the waiting ones with their full count, a page of its
  pending approvals with theirs, its unread messages; with the viewer's vault open also its
  charter and spend, its month (the runs that ended this month by how they
  ended, the share that needed the owner's OK, and its spend — priced and
  subscription-estimated — from the same function as its budget's alert),
  clearance, boards and envelope. An agent's envelope
  is read where it lives: each node reads those of the Claude Code agents
  it hosts off the runtime and publishes a summary (network, set, held
  there, when) in its node-list entry, which other nodes' rosters show as
  that host last said (and the node list itself, `GET /v1/nodes`, only
  with the viewer's vault open). A few reads serve every agent; per agent
  only index searches.
- **An agent's tasks** (`GET /v1/agents/tasks`, its page's Tasks; core
  `store/agent_work.rs`, daemon `agents/work.rs`): what it has now, then what it
  did, newest first, a page at a time by the index of when runs ended. How a run
  ended is read in one place (`run_end`: its status, what it said, its checks),
  for the rows, the counts and the card. With the vault shut, a task of the
  vault's is neither listed nor counted, and what a run said shows only where its
  report may be read. `GET /v1/agents/tasks/{id}` is one task whole: its
  sentence, times, to-do, report, and with the vault open its cost, which is
  "not known" when nobody recorded it.
- **The digest** (`GET /v1/agents/digest`, the Desk's "All updates"):
  counts of every item, then items — what moved since the viewer last
  looked (finished runs with their reports, settled threads — a thread
  settled more than once at its latest settlement, with its summary as it
  stands; decided by when THIS node saw each run finish or thread settle,
  `moved_at`, set once by trigger as the row enters that state, written
  here or synced — never the sending node's event time, so what syncs in
  late is still news; a page at a
  time, oldest first — a second holding more than a page comes a page at
  a time too, and the mark says how far into it, once that second has
  ended (what moves in it later could sort behind such a mark) — and "I've looked" moves
  the mark past that page only), what's stuck (failing or waiting orders, runs waiting or overdue
  — each by its own limit, a procedure's or its agent's as its host holds
  it, published in the node list —,
  budgets near their limit), what needs the owner (approvals, proposed
  posts and held entries on boards, held sends). "Last looked" is
  node-local per viewer. Every line passes the vault: a locked viewer sees
  no private memory, no task of a vault-open ask, no vaulted board, no
  board entry carrying what the vault now holds, and no spend, and nothing
  is counted for what it can't see; what it can't see is never read in
  place of what it can (hidden threads and approvals are left out before a
  read's limit, waiting entries are read to the end while locked, a page
  at a time by a few statements; with the vault open they are counted by
  one). Each page is a bounded read that
  seeks from where the last one stopped, never the whole backlog again.

### Trust in content

Agent-proposed memories go to `quarantine` and wait for the user; once
let in, their origin names the agent that proposed them, the user who
accepted, and the agent's task. An agent task records everything outside
the user's words it read (`agent_tasks.inputs`) and everything it wrote
(`outputs`); the first outside read taints it, and every later action
waits for the user (the taint rule). A task on a harness Hearthloom can't
see inside (Hermes, OpenClaw) is tainted from the moment it runs.

What counts as the user's own words is decided when a check reads, not
when the text lands: `trust = 'self'` from a source the user writes. A
source others can write (`OTHERS_WORDS_SOURCES`: message threads, web
titles, assistants' replies, invitations, scans, and also git histories
and Substack publications) is outside text however it was stored (and
is stored `imported`: on arrival, and for rows stored before by the v61
and v73 relabels) — with
one owner setting on top, "this source is mine" (v68,
`store/owned.rs`). The user lists a repository (by its remote address)
or a publication (by its host); within a listed repository, commits whose
author address is one of the user's own (every connected mailbox and its
aliases on any node, and the addresses on the user's profile card) count
as the user's words — except merges, commits co-written with anyone else
(a `Co-authored-by:` trailer, which Claude Code adds) and commits with
a run of one of the user's agent tasks anywhere between their author
date and their commit time (a rewrite keeps the author date and the
last one sets the commit time, so an agent's rewrite in between leaves
no time of its own).
The git importer records each commit's parents and commit time for this;
a commit an earlier version imported has neither and stays outside text,
as does one at a shallow clone's cut-off, whose parents git doesn't show
(recorded as not fetched). An agent task never closed counts as running
for at most the longest run can last after its latest stamp when the run
started in Claude Code or is a standing order's procedure, which
Hearthloom stops at its time limit (each task keeps the harness its run
started on, `procedure` for a procedure; the agent's setting can
change while a job is out); a task sent to a harness that runs on its
own (Hermes, OpenClaw), or whose harness wasn't kept, counts as running
until it is closed. The idle
refresh leaves out a checkout that overlaps an agent's working folder.
Git doesn't check an author address, so a listed repository is only as
trustworthy as who can get commits into it. A listed publication counts
whole, guest posts included; the Substack importer files a post only
under the host that served it and records that host as the post's first
line — a post an earlier version imported, without that line, stays
outside text. The list is owner-only, needs the vault open to add to, is
mirrored and journaled between the user's nodes, and is applied in
`first_untrusted_episode` and `entity_names_unverified` — the two checks
behind Ask's outbound gate, traverse names and the agents' taint rule.
While a repository is listed, adding an address of the user's (on the
profile card, as a mailbox's alias, or by connecting a mailbox) needs the
vault open as well, and address changes appear in the list's history.
Stored trust never changes, and every doubt (an unknown writer, a writer
other than the source's own importer — an ember's write never passes for
one —, an unreadable author line, no known address of the user's) keeps
the text outside. Sources whose items mix authors or carry fetched
content (iMessage, Chrome, Claude Code, chat exports, invitations, scans,
media) can't be listed.

Promoted content from untrusted origins is quarantined first.
Credential-shaped tokens are redacted from everything Ask shows a model.
Records keep every character as it arrived; text going to a model
(every prompt, agent briefs, MCP results) drops the characters a reader
can't see (`hearthloom_core::unseen`), and approval cards show them as
marks. Other people's words in a prompt sit inside a tag that
`fence::outside` keeps them from closing.

## 10. More than one node

Two different relationships exist between nodes. They use different
endpoints and different trust models, and they must stay separate.

### Peering: one owner, full trust

Two nodes owned by the same person replicate everything, including
private data, under `/v1/sync/*` with the `peer` scope.

- **Multi-master merge.** Both nodes are authoritative. Operational rows
  are upserted by id under last-writer-wins and never replaced wholesale;
  rows unique to one side survive.
- **Deletes travel only through the journal.** A delete tombstone in
  `op_journal` is replayed on the peer, and the mirror refuses to
  resurrect a row older than a local tombstone.
- **Provenance rides the episodes leg**: each episode's origin is sent
  beside it (a pull page's `origins`, a push body's `origins`), only a
  `peer` key's are believed, and each node adds itself to the route.
- **Legs by kind**: episodes, the operational mirror, the journal,
  extraction verdicts, photos, locations, device state, contacts,
  sharing posture, plugin data, telemetry and the usage ledger.
- **The push bus** (`bus.rs`): a server-sent event stream of hints that
  something changed. A hint triggers a debounced sync; data never rides
  the bus.
- **Key sync**: the LLM key is sealed to the peer's public key so the
  always-on node can think.
- **Default**: any new table holding user-visible state gets a sync leg
  unless an exclusion is decided and written down.

Peering stays simple on purpose. There is no capability negotiation; a
missing endpoint is detected and skipped.

### Lookups on another node

Spokes dial the hub; nothing dials a spoke. When Ask needs an archive
another node holds, the lookup goes through the hub (`lookups.rs`): the
asking node posts it (`/v1/sync/lookup`, peer keys only), the hub hints
its spokes over the push bus (`lookup.requested`, repeated while
unclaimed), the holder fetches what is for it, runs it under its own
privacy rules with the asker's vault state, and posts the answer, which
the hub hands back. Requests live in the hub's memory for seconds; a node
that is asleep doesn't answer and Ask says so.

### Federation: many owners, bounded trust

Connected friends reach a deliberately small surface: `/v1/network/*`
and `/brain`, with the `friend` scope.

- **Consent matrix** (`store/sharing.rs`): a default template plus
  per-friend overrides across classes (episodes, tasks, notes,
  relationships, profile), and explicit per-item shares that punch
  through. Private is never grantable.
- **Can, may, will-enforce.** What a node can do is a capability; what
  it offers a given friend is computed from grants; what is enforced is
  the scope guard at read time. The offer is a courtesy and the guard is
  the control.
- **One friend write**: toggling an item on a shared checklist.
- **Compatibility**: gate on a protocol number and capability strings,
  never on a release version. Fields are only ever added.

## 11. Surfaces

- **Dashboard**: a single-page app embedded in the binary and served at
  `/`, with no build step and no CDN. Desk is bounded: quick capture,
  three owner decisions with an exact remainder, five tasks, three projects,
  two updates and three note links. `#/desk/tasks` keeps the full task
  workflow; named sibling routes keep projects, goals, updates, mail,
  shared work and ember widgets. Undated tasks remain open but are excluded
  from `open_tasks_today` and stats `tasks_due`; #today assigns a date.
  Agents opens with one supervision roster and decisions. The full decisions
  view pages action approvals and held messages through the existing owner-only
  list APIs (`offset`), links every waiting board, and includes every pending
  owner check. Approval privacy filtering precedes pagination and counting. Agent routes have
  Work, Tasks, Messages, Memory, Access & rules and Setup, with separate routes for schedules,
  messages, runs, recipes/tools, global rules and adding an
  agent. `agent-tasks.js` draws an agent's tasks (every agent's in History) and
  one task whole; it fetches for itself and keeps the list in place while a task
  is open. The Desk's lists show a task's line and a mark when it has a note.
  Opening one reads `GET /v1/tasks/{id}`; its note is saved with the version that
  was read, and a 409 shows both texts. Words not saved yet live in `notes.js` by
  task, not in the page, so a redraw, another page, a failed save or a locked vault
  doesn't take them. Connected apps now live at `#/integrations/apps` (the Agents link
  and former route still lead there). Access & rules uses five closed
  subject groups with saved effective values and draft indicators.
  Settings is a searchable directory leading to focused subject routes;
  Integrations lists connected items before its searchable Add a connection
  catalog. Background passes have purpose groups and separate enabled,
  readiness, outcome and next-eligibility fields; no scheduler or schema
  behavior changes. `configuration.js` shares routing, disclosures, per-form dirty
  baselines and vault-region notifications; profile, privacy, background work,
  connections and imports have separate modules.
  `supervision.js` shares summary rendering; `dialogs.js` manages focus. Other views: Notes, Memories (the workbench with the Dial
  timeline), Relationships, Day, Search, Tend, Privacy, Integrations,
  Settings, Ask, and a Visualize group (Loom, Orrery, Constellation and
  Galaxy, Atlas, Pulse, Biography, Ribbons). New asset files must be
  registered in `dashboard.rs`.
- **CLI**: every command is an HTTP call. `hearthloom doctor` turns the
  known failure modes into checks; `status`, `auth`, `key`, `vault`,
  `export`, `sync`, `ember`, `eval` and `bench` cover operation.
- **About me** (in the menu): everything Hearthloom holds as true about
  its owner in one place, with origin, evidence and the controls to
  correct it, plus the exact briefing agents load.
- **Spend** (in the menu): every model call from the usage ledger,
  priced at read time and broken down by day, model, purpose, provider
  and tier, with per-question costs and a CSV report. Locked with the
  vault.
- **MCP** at `/mcp`: stateless, five memory tools (search, fetch,
  traverse, recall, propose_memory) plus one fixed coordination set
  (inbox, send, board) that only an agent's key sees, and only as its
  clearance allows. Every tool carries annotations (read-only or not; none
  destructive or open-world), `initialize` carries instructions (for an
  agent's key: its name, role and what it may read, by compartment name),
  and every result carries `structuredContent` beside its text. `fetch`
  reads one memory by id under the same guards as search; a memory the
  caller may not read is not found.
  New capability is added as parameters, not tools: `propose_memory` can
  also add a task or note directly when the calling key holds write on
  that class.
- **`/brain`**: a read-only, file-shaped view (BRAIN.md, days, entities,
  goals) that always serves the vault-locked view. HearthFS mounts it.
- **Plugins ("embers")**: sidecar processes with scoped tokens behind a
  default-deny route ceiling. Their storage is mediated by the daemon,
  and their UI runs in sandboxed iframes, never in the dashboard origin.
  One handshake serves every ember: the node's `/assets/ember.js` in the
  page and `/assets/ember-shell.js` in the dashboard, which hands the
  page its token once per load; ember pages open only inside the
  dashboard. A registry distributes signed packages. On a Mac launchd runs their
  programs; elsewhere (hosted nodes) the daemon supervises them. An
  ember can publish files under `/.well-known/`, keep sealed secrets
  (never exported or mirrored), and borrow the node's address for an
  OAuth sign-in (`/plugins/<name>/oauth/callback`). Hosted nodes
  install only registry-verified packages.
- **Notifications**: a queue of hints with a link allowlist, exchanged
  both ways between peers.
- **Full export**: one zip that can rebuild a node (database snapshot,
  readable tables, files). It requires the vault unlocked, and restore
  applies only to an empty node and writes only what an export holds (no
  settings files, keys or database files). On a hosted node a restore
  brings no ember code: the restored embers are taken off until installed
  from the registry again, with their data kept.

## 12. Running it

- **Local**: launchd keeps `hearthloom daemon run` alive on
  `127.0.0.1:43278`.
- **Hosted**: a Fly machine per tenant, one volume, deployed by updating
  the machine's image in place. Never `fly deploy` against a tenant app.
- **Observability**: `monitor.rs` samples vitals every minute into
  `syslog` and `health_points`. Sentry is optional and gated by both
  operator config and user consent.
- **Evaluation**: `hearthloom eval` checks the fast paths with no tokens
  spent. `hearthloom eval --ask` runs the Ask engine and reports rounds,
  tokens, cost and latency; use it before and after changing a model or
  the Ask loop. `hearthloom bench` measures query latency.

## 13. The rules that hold it together

Each of these encodes an incident or a hard decision. The detail and the
history are in `CLAUDE.md` and the design log.

**Data**
- Episodes are append-only; edges are invalidated, never deleted; merges
  are reversible.
- Operational writes journal a full post-image first.
- Every table and home directory is classified for export.
- Peer sync merges and never replaces; deletes cross only by journal.
- Every reader of the record honours supersession (so retirement); a
  build-failing test scans for readers that don't.
- A ref's shape never decides supersession for a source whose refs come
  from outside: only the record's own revisioned sources, an ember's own
  writing, and the owner's repairs supersede — the last two judged by the
  recorded writer.

**Privacy**
- Every new read query carries the scope guard.
- Whose words a text is gets decided at check time, through one judge
  (`OwnedWords`) — never by rewriting stored trust.
- Private never reaches a cloud pass or a persisted artifact — or an
  agent, at any clearance.
- Content reaches an agent only through the one flow check
  (`flow_check`): its key's reads, its briefs, its messages and its
  boards. A new path that hands an agent content calls it.
- Agents talk only through Hearthloom: the server names every sender, a
  talk list bounds whom an agent may message, every send is decided, and
  reading another agent's words taints like reading the record.
- The owner's stop holds wherever the agent could start: every task start,
  every order run, every hand-off and its key's door check it, and a stop
  that can't be read is a stop.
- Enforcement lives in the store and the tool layer, not in a prompt.

**Cognition**
- LLM spend stays off the query path, except Ask and goal creation.
- Every LLM call goes through `llm::call`.
- LLM output lands as episodes or labels, and inferences pass through
  Tend.
- The Ask system prompt stays byte-stable so it caches.

**Performance** (the store is one fair mutex; a long hold freezes the
node)
- Cap every traversal.
- Never join FTS on an id; use the rowid pointer.
- Heavy handlers and passes run on blocking threads and cache if polled.
- A time limit stops the query itself, not only the wait for it.
- Loops that retake the lock sleep between batches.

**Interfaces**
- MCP keeps five memory tools plus the one fixed coordination set
  (inbox, send, board); modes are parameters, never new tools.
- Wire formats are additive; unknown fields are ignored; a missing
  operation is skipped, not fatal.
- The system stays useful with no LLM provider and no embedding model.

## 14. Known gaps

Things this document's author looked for and could not confirm, or that
are decided but not built:

- An owner repair re-derives a memory's entity links from the corrected
  text and carries over only the links the extraction pass found; the
  edges the old text asserted keep their support from the replaced copy
  (as with every superseded episode), so a leaked calendar attendee's
  `attended` edge stays until something retracts it. Repairs reach mail
  stored under `mbox` and events the `.ics` importer stored; a promoted
  message isn't covered, and an event the live calendar feed stored is
  left as it is (`other_writer`), as is a memory whose original the node
  didn't record the writer of (synced before provenance). A mail memory
  whose Message-ID names archived messages that read differently is left
  (`ambiguous`).
- `repair copies` can't settle two nodes' copies of one day that hold the
  same count with different texts (the growing rule names copies by their
  count). `repair photo-days` sets the minted ledger only on the node it
  runs on; another node keeps its own until the repair runs there too
  (the re-minted day reaches it either way). It checks coverage against
  the photos stored on its own node: a node holding photos not yet synced
  there shows the re-minted day until they arrive and the finalize pass
  mints the next revision (as with any finalize revision). A re-minted
  copy keeps the links of the text it was made from, not its edges.
- `repair chatgpt` and `repair health` can only tell an older export by
  what it lacks: a ChatGPT transcript is left when it holds a turn the
  export doesn't, a health day when it names a tracker or a kind of
  measure the export doesn't hold for it — fewer samples from the same
  tracker can't be seen. Give the newest export.
- Retirement can't trace everything a memory touched: entity attributes
  (an email address it introduced) don't record their source, nor do
  relationship briefs and topic pages; digests and weekly reviews written
  before v59 are matched to a memory by time window, not by a recorded
  read. The preview says so each time.

- Derived episodes (digests, chapters, self-model propositions) are
  minted with trust `agent` regardless of what they summarised. Nothing
  carries the lowest input trust forward (their recorded inputs are shown
  under "How it got here").
- Git commits are stored as `imported` (v73 relabelled the ones an
  earlier build stored as `self`): whose words a commit is gets decided
  when it's read, by the owner's "this source is mine" list and the
  commit's author check (see THIS SOURCE IS MINE in CLAUDE.md). Episodes that reached a node by sync before v61 have no
  origin beyond the node that sent them; the origin node knows, but no
  leg back-fills it.
- Ask's conversation is one growing string, so only the system prompt
  caches.
- The Ask eval's retraction cases are templates until the owner supplies
  ground truth.
- A local distilled extractor for the sources kept off the cloud is
  scoped in the design log and not started.
- Federation's versioning and manifests are designed and deferred until
  federation grows beyond the current friend surface.
