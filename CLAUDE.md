**Need the whole system in your head?** Read `architecture.md` (repo
root) first: the parts, the data model, how data flows, and which rules
hold it together. This file stays the edit-time rulebook (invariants,
deploy, gotchas) — put system description there, not here, and update
`architecture.md` when a change alters the shape it describes.

# Hearthloom

A local-first personal second brain: an episode-sourced, bi-temporal knowledge
graph in one SQLite file on the user's disk, with an embedded dashboard.
`architecture.md` describes the system; this file is the edit-time
rulebook. If a `CLAUDE.local.md` exists next to this file, read it too: it
holds the maintainer's local deploy settings and points to local work
notes (design log cited below by date, plans, research), which are
not part of the repository.

## Build checks (run all of these before calling anything done)

```
cargo fmt --all
cargo build --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

GitHub Actions runs the same checks on Linux (how hosted nodes run) and
macOS for every push to `main` and every pull request
(`.github/workflows/ci.yml`: unformatted code and clippy warnings fail
it), with CodeQL and a gitleaks secret scan alongside: check `gh run
list` after pushing. CI uses the newest stable Rust, so a Rust release
can add clippy lints that fail it until they are fixed. Because of the
Linux job, a shell-out to a macOS-only tool (`ditto`, `launchctl`,
`osascript`…) needs a fallback or a `cfg` gate. `audit.yml` checks
`Cargo.lock` against RustSec when dependencies change and once a week
(`deny.toml` holds the policy). GitHub's advisory database, which
Dependabot uses, misses most RustSec advisories, so a red audit is the
signal to `cargo update -p <crate>`.

**CodeQL false positives.** CodeQL treats every argument of an axum
handler as outside input, the server's own `State` too, so a path built
on the home folder read as user-controlled wherever a handler reached a
file read (most of the path-injection alerts dismissed before
2026-11-17). The model pack in `.github/codeql/extensions/hearthloom-models/`
(code scanning loads it by itself) marks what `Home`'s folder methods
return as safe for path injection; a new `Home` method that returns a
folder gets a row there, and so does `plugins::in_package` (a package
path checked to stay inside the package, `package.model.yml`). Path parts that come from a request are still
tracked. CodeQL runs from `.github/workflows/codeql.yml` (advanced
setup; GitHub's default setup stays off, or it refuses the workflow's
results), whose Rust extractor leaves out `#[cfg(test)]` code
(`CODEQL_EXTRACTOR_RUST_OPTION_CARGO_CFG_OVERRIDES: "-test"`): test
fixtures were most of what it reported. The logging query still flags a
value whose NAME sounds sensitive (`uid`, user id, session id, account,
token, password, health terms) once it reaches a printed or logged
message, numbers included, so don't name such values that way.

Deploying: `cargo build --release && install -m 755 target/release/hearthloom
~/.local/bin/hearthloom && launchctl kickstart -k "gui/$(id -u)/com.hearthloom.daemon"`.
The daemon runs under launchd on the developer's machine — deploy after changes or
the running daemon won't have them. **Do not kickstart while a consolidation
or ingest is in flight** (check daemon.log); it kills the request.
**Deploy footguns (2026-07-27):** (1) a stale/orphan daemon can keep serving
OLD embedded assets through several kickstarts — if a CSS/JS change "won't
take," kill the `:43278` port-holder directly (`lsof -nP -iTCP:43278 -sTCP:LISTEN`
→ `kill -9`) THEN kickstart, and confirm the served asset changed
(`curl -s localhost:43278/assets/app.js | grep <marker>`). (2) NEVER bump a
version with `open("Cargo.toml","w").write(open("Cargo.toml").read()...)` — the
`"w"` truncates the file BEFORE the read runs and wipes Cargo.toml; use the
two-statement read-then-write form (or `sed -i ''`).
**Wedged-daemon trap (2026-07-14):** if `/health` times out (HTTP 000) and
daemon.log has stopped growing, look for ORPHAN daemons contending for :43278 —
`hearthloom` CLI/build commands auto-spawn a daemon when they can't reach one,
so a hung launchd process leaves `target/debug` and `target/release` daemons
fighting the port. Fix: `pkill -f "target/.*hearthloom daemon"` then
`launchctl kickstart -k`, and confirm exactly ONE survivor with
`pgrep -fl "hearthloom daemon"` (only the `~/.local/bin` one is launchd-managed).
**The deployed artifact is `hearthloom` (the CLI) — launchd runs
`hearthloom daemon run`.** There is ALSO a standalone `hearthloom-daemon`
binary; installing/kickstarting THAT changes nothing (launchd never runs
it) and your fix silently "doesn't take" — a full debugging detour on
2026-07-11. Verify with `launchctl print gui/$(id -u)/com.hearthloom.daemon
| grep program`. Dashboard assets now send `Cache-Control: no-cache`
(dashboard.rs), so a normal browser reload picks up a deploy — before that,
stale cached JS made fixes "not show" (clicks did nothing).

Verify UI changes with Playwright driving installed Chrome
(`chromium.launch({ channel: "chrome", headless: true })` from a /tmp
workspace with `npm i playwright`) — screenshot + pageerror check.

## Design laws (non-negotiable)

1. **User owns the substrate.** One SQLite file (`~/.hearthloom/hearthloom.db`)
   + plain files under `~/.hearthloom/raw/`; every index rebuildable from the
   episode log; no cloud dependency to function (three.js is vendored; no CDN).
2. **Zero gardening.** No feature may depend on the user maintaining links,
   tags, or merges. The one exception: yes/no prompts on the Tend page
   (merge reviews, quarantined memories).
3. **Retrieval is the product.** LLM tokens are spent at ingest and idle time,
   never on the hot query path. FTS and graph traversal are always fully local.
4. **The daemon is the sole writer.** No process opens the SQLite file except
   `hearthloom-daemon` — the CLI, adapters, agents, and the dashboard go
   through its HTTP API on loopback (127.0.0.1:43278). Every write carries
   actor identity (`human:… | agent:… | adapter:…` + session id) and lands as
   an append-only event with an idempotency key in the `mutations` log.
5. **Provenance everywhere.** Entities/edges back-point to supporting episodes;
   episodes carry source, trust tier, event time (with tz offset AND
   uncertainty — never optional), ingest time, and scope label
   (`work|personal|family|health|private`).

## Layout

- `crates/hearthloom-core` — schema (migrations via `PRAGMA user_version`,
  **currently v92**: v92 the note of a task an agent made (`agent_todos.note`)
  and work suggested for one of the owner's agents (`agent_todos.suggests`: the
  name as written, '' = none named, NULL = no such thing; the migration moves
  there, once, what waited in quarantine, `take_in_assignments`, and gives goals
  the notes made for them, `repair_goal_notes`) — see WORK SUGGESTED FOR AN
  AGENT, v91 what the owner told an agent (`agent_guidance`, on
  the operational mirror; `agent_tasks.told`, JSON `{n, newest}`, how much of
  it a run had; `channel_asks.agent`, whose own place a question was asked in,
  and `channel_asks.told`, what it did to what that agent was told) — see WHAT
  THE OWNER TOLD AN AGENT and MESSAGING CHANNELS, v90 the owner asks in a messaging channel
  (`channels.ask_since` + `sees`, `channel_asks`) — see MESSAGING CHANNELS, v89 messaging channels (`channels`, `channel_outbox`)
  — see MESSAGING CHANNELS, v88 what agents tell the owner (`agent_log`) and how each
  communicates (`governance.comms` + `comms_at`, its own LWW) — see WHAT
  AGENTS TELL THE OWNER, v87 what an agent or connected app sees beside its
  memories (`governance.sees` + `sees_at`, JSON kind → level, its own LWW —
  see WHAT AN AGENT CAN SEE), v86 the tasks agents make (`agent_todos`, never rows of
  `tasks`), v85 a to-do handed to an agent (`tasks.handoff`, JSON) — see for both
  "The to-do list is where agents are asked for work", v84 the node's OAuth server for MCP clients
  (`oauth_clients` — a pre-registered confidential client per connection:
  its secret's SHA-256, its kind chatgpt|claude|local|other, which fixes
  its redirect addresses (core `oauth.rs::redirect_allowed`, exact
  strings; an `other` client's one https address in `redirect_uri`), and
  the agent-bound API key its tokens stand for; `oauth_tokens` — access
  (1 h) and refresh (30 days, rotated; an old one coming back revokes its
  `family_id`) tokens by hash; node-local like api_keys/sessions:
  Excluded from export, Never for raw SQL, on no sync leg — see THE OAUTH
  SERVER), v83 `ember_contributions` (what an installed ember
  brings — recipes, skills — with each item's text, digest, the key its
  release was signed with, and the digest the owner adopted it at;
  node-local like `plugins` — see WHAT AN EMBER BRINGS), v82 agent recipes and acceptance checks
  (`agent_tasks.recipe` — `{id, title, digest}` of the recipe a task was
  made from; `agent_tasks.checks` — its checks, frozen when it is made;
  `agent_tasks.check_results` — their answers, merged from both copies;
  `orders.recipe` + `orders.checks` — what each run of an order is made
  with; all synced (the agents leg lists them, the operational mirror
  carries every order column) — see AGENT RECIPES), v81 `agent_tasks.held_writes` (how many of a task's
  writes — a message, a board entry — were held for the owner's OK, counted
  in the write's own transaction, `coordination.rs::count_held` — on every
  task its agent runs when the write names none (two ran at once); a count
  that only grows — the owner's decision changes the write's status, never
  it — which an agent's month on its roster card counts as a run that put
  something to the owner; synced on the agents leg and merged from both
  copies, the greater count, whichever row wins (`GROWS_ONLY` in
  `agents_sync_apply`); never noted in `outputs`, which is what the run
  WROTE as provenance shows it and stops at 200 entries — an earlier build
  of v80 noted them there, and the migration counts those notes and takes
  them out, relay stamps left as they are, `supervision::MOVE_HELD_NOTES`;
  made only where missing), v80 THE STOP SWITCH (`governance.stop` — the owner's
  stop of an agent, JSON `{stopped, why, by}`, NULL = never stopped,
  beside its policy, clearance and charter, synced and journaled with
  them, LWW by ITS OWN stamp `governance.stop_at` (`supervision::stop_lww`,
  the charter's stamp rules, a tie to the stop; a row without the field —
  an older node's — leaves it as it is); `agent_tasks.moved_at` and
  `agent_messages.moved_at` — when THIS node saw a run finish (done |
  failed) or a message settle its thread (settles, sent), whole-second
  UTC, set by trigger as the row ENTERS that state (written here or
  synced) and never again (`supervision::MOVED_AT_DDL`; node-local — no
  leg sends it, and `messages_apply`'s replace keeps the one held here);
  the migration stamps rows that moved before it with their own event
  times, the relay stamps' triggers set aside so nothing is resent;
  indexes for the supervision views:
  `idx_agent_tasks_agent` (agent, finished_at), `idx_agent_messages_status`,
  `idx_agent_tasks_moved` (moved_at), the partial
  `idx_agent_messages_settled` (moved_at, thread) and the
  partial `idx_board_entries_waiting` (created_at, id) — the digest's
  pages, each a seek from where the last stopped, their conditions
  repeated by the queries that name them (`SETTLED_LATEST`,
  `ENTRIES_WAITING`); columns and indexes made
  only where missing, and those two made again over what an earlier build
  of v80 made (`idx_agent_messages_settled` on sent_at, or (sent_at,
  thread), `idx_board_entries_status`) — see SUPERVISION AND THE STOP
  SWITCH), v79 COORDINATION (`agent_messages` — one message: a
  server-named sender `agent:<id>` | `owner` | `system:<what>`, one
  recipient (an agent id or `owner`), a thread, the body (bounded), the
  labels it carries, sent | held | refused (+ why) | trimmed, read and
  acknowledged stamps, `settles`; its own leg /v1/sync/messages, LWW by
  `updated_at` with read/acknowledged/filed/trimmed merged from both copies
  (`merge_for_good`), paged by the relay stamp `synced_at` (made by the
  migration, the mail_matches precedent — not in RELAY_STAMPED), not
  journaled — a log, its reads, acknowledgements and trims in the
  mutations log; `board_entries` — a board's entries, each with its
  writer (`owner` | `agent:<id>`), kind entry | section | proposal,
  live | held | refused | trimmed, a proposal's outcome; mirrored and
  journaled (`board_entry`) like the notes they belong to;
  `notes_index.board` + `.compartment` — a board's name and its ONE
  compartment (kind `board`); see COORDINATION; each made only where
  missing), v78 standing orders (`orders` — an agent, the owner's
  objective and what to report, a schedule and/or a trigger, an optional
  procedure (script path + the commit the owner approved), `needs`,
  enabled, `host` + `resumed_at` (the one node it runs on, and since when);
  mirrored + journaled + tombstoned like tasks, LWW by `updated_at`, which
  only the owner's edits and a move's pause move; `order_consumed` — what
  each order's trigger runs were started with, node-local, carried by a
  move; `agent_tasks.order_id` + `order_slot` (`<kind>@<RFC 3339 UTC>`)
  name an order's run, whose task id is derived from them, and
  `agent_tasks.order_gen` the order's generation it was made in (its host
  and `resumed_at`);
  `agent_tasks.clearance_at` — the agent's clearance a run started under,
  its stamp and a hash of its value; a run also keeps the harness it
  started on, `procedure` for a procedure — see STANDING ORDERS; made only
  where missing: a build of it from before the renumbering stored it as
  v75, a later one as v77),
  v77 A NEW AGENT STARTS WITH NO MEMORY — no column; an
  agent with no clearance stored now reads as `none` (it read as `all`),
  a new agent has `none` stored when it is made, under the oldest stamp,
  in the same transaction (`clearance::start_with_no_memory`), and the
  migration stored what every agent THIS NODE HOSTS could read (`all`, or
  its legacy key areas as compartments — `keep_hosted_agents_clearance`),
  under the oldest stamp — never an agent known only from the directory,
  whose host decides (the `ask_may_use` rule of v75); see AGENT CLEARANCE.
  A file at v76 that already holds a clearance under the oldest stamp
  skips it (`clearance::started_with_no_memory`): an earlier build of
  these changes numbered it v76 and ran it, and running it again would
  widen an agent moved there since without one — so keep the check.
  v76 `governance.charter_at` — a charter's own LWW
  stamp, as the clearance's `clearance_at` (`charter_lww` on the agents
  leg; a policy edit's `updated_at` never moves a charter, and a charter
  change never touches `updated_at`; only a real whole-second UTC stamp no
  more than a day past the node's clock, whatever stamp it holds,
  `charters::takes_stamp`, is ever taken from a peer or a bundle). Added
  only where missing (development builds stored the charters with it, at
  v75 — or at v74, as an earlier one numbered them); a charter stored
  without one gets one — the grandfathered default the oldest stamp, one
  the owner set under a build that kept none its `updated_at`. v75 agent
  charters and the fetch envelope
  (`governance.charter` — role, strengths, monthly budget, the commands
  that count as reading, `ask_may_use`; synced and journaled with the
  policy row, NULL = none, which Ask may not use; the migration set
  `ask_may_use` on for every agent THIS NODE HOSTS — never one it knows
  only from the directory: a node upgrading after the host can't tell
  whether the agent was made since, so the host's own migration decides —
  that charter and any row it added at the oldest stamp so they never
  outrank a newer word; `agent_tasks.preset` —
  NULL or `fetch`; `agent_tasks.chain_from` — the fetch task an acting
  task takes its input from; `agent_tasks.output_labels` — the labels of
  what a task brought back; see CHARTERS AND ENVELOPES; each column is
  added only when it's missing, and `ask_may_use` is switched on only by
  the open that adds `governance.charter`: a file an earlier build of
  these changes made, which numbered them v74, already has them, and an
  agent made since then started without Ask — so keep both checks),
  v74 agent clearance and content labels
  (`governance.clearance` — an agent's clearance beside its policy
  override, synced on /v1/sync/agents and journaled with it, NULL = the
  default; `governance.clearance_at` — its own LWW stamp; `agent_tasks.taint_labels` + `ask_log.taint_labels` — the
  labels of the outside text that tainted it; `agent_tasks.brief_limited`
  — why a brief was cut back to the owner's words; `agent_tasks.
  brief_labels` — the labels of what the brief carries, checked again at
  dispatch; `ask_log.asked_by` — who asked, as the server named it, NULL
  for a turn recorded before; `idx_agents_key_id` — the agent that reads
  with a key, looked up on every request by a scoped key that names no
  agent (`agent_holding_key`); see AGENT CLEARANCE; each column (and the
  index) is added only when it's missing: a file reopened with its `user_version` put
  back, as tests do, already has them, and so does one an earlier build
  of these changes made, which numbered them v73 — so keep the check),
  v73 data only — git and Substack rows an earlier
  build stored at trust `self` become `imported`, as v61 did for the
  sources it knew (`provenance::v73_relabel_sql`; no table changes, so an
  older build still opens the file), plus `idx_agent_tasks_finished` and
  `idx_agent_tasks_span` (the owned-sources check looks up only an agent
  run going while a commit was made — see THIS SOURCE IS MINE; it replaces
  the `idx_agent_tasks_long` an earlier build of v73 made) and
  `agent_tasks.harness` (the harness each run started on, synced with the
  task; an added column an older build ignores) and
  `repair_copies.recorded_at` (when each run's copy was recorded on this
  node, the relay stamp's clock: the repairs leg sends with a run only the
  copies recorded since the peer's cursor; rows from before take their
  run's stamp; an added column an older build ignores; its index
  `idx_repair_copies_recorded` finds the copies a page's stamps cover
  without reading the whole set) — these five are
  made whenever a v73 database lacks them, as one an earlier build of v73
  made can, v72 `repair_revived` (the copies an undone owner
  repair run made that a later read of the owner's files put back in view
  — a set every node unions, carried with each run on /v1/sync/repairs, so
  every node puts the copy back; see OWNER REPAIRS), v71 `repair_copies`
  (the copies each owner repair
  run made, on any node — a set every node unions, carried with each run
  on /v1/sync/repairs; an undo reaches a copy through any run that made
  it — see OWNER REPAIRS), v70 `mail_thread_messages.memory_refs` (the keys
  each message's memory can be stored under, kept in the observing node's
  thread index so triage's last look before a model finds a private
  memory by the import's key, as `observe` does — see MAIL TRIAGE), v69
  `repairs` (owner repair runs — synced on
  /v1/sync/repairs, LWW by updated_at, an undo stays undone — plus the
  partial index `idx_episode_origin_repair` that finds a run's corrected
  copies; see OWNER REPAIRS), v68 `owned_sources` ("this source is mine": the
  repositories and publications the owner says are theirs, keyed per
  source — git by remote host/path, substack by host; mirrored +
  journaled like mail_rules, deterministic id from source + key; read
  only when the taint checks run — see THIS SOURCE IS MINE), v67
  `photo_replaced` (every key a photo point took
  the place of: a Mac scan records the key an earlier scan gave each photo
  — the library's file name — whether or not it is stored here, and moves
  a point stored under it to its original-name key, the phone's identity;
  each point's export carries all its replaced keys as `replaces`, so every
  peer drops the old points, and a replaced key is never stored again, as
  a point or a `photos` location observation. A point that moves or
  arrives takes a position past every removed point's
  (`photo_point.removed_position` in consolidation_state) — the photos leg
  pages by rowid, and a reused rowid sits behind a peer's cursor. A
  duplicate dropped from a day this node minted lowers that day's ledger
  count only when the day was minted with it (the point stored no later
  than the day's `minted_at`), and the point that takes a minted point's
  place in that day is dated to the mint, so the photo's next merge still
  finds it counted; a union that equals the minted set puts the
  ledger count back to the union's in the finalize pass. An observation
  under a replaced key moves with the photo even when its point never
  arrived — store/photo.rs), v66 several mailboxes (`mail_drafts.account`,
  `mail_matches.account`: the mailbox a draft answers from and a match
  came in — see SEVERAL MAILBOXES), v65 reply drafts (`mail_drafts`
  mirrored + journaled — see DRAFTS NEVER SEND), v64 embers' mail watches (`mail_watches`,
  `mail_ember_views` mirrored + journaled; `mail_matches` the delivery
  queue, its own id-keyed leg /v1/sync/mail_matches — see EMBERS SEE
  MAIL), v63 mail threads + the owner's mail rules
  (`mail_threads`, `mail_rules` mirrored + journaled; `mail_thread_messages`
  the observing node's index — see MAIL TRIAGE), v62 goals carry `updated_at` (`intents`; bumped by
  every write to a mirrored column, never by the node-local watch
  progress — see THE OPERATIONAL MIRROR invariant), v61 provenance (`episode_origin` — where each
  episode first entered one of the owner's nodes and the route it took;
  `agent_tasks.inputs`/`outputs`; and the one-time relabel of others'
  words from `self` to `imported` — see the PROVENANCE invariant), v60
  the movement layer (`movement_observation`
  with `subject` me|vehicle:<ember>:<id>, `vehicle_profile` +
  `trip_attribution` synced LWW via /v1/sync/vehicles, movements via
  /v1/sync/movements, node-local `trip_day`; daemon trips.rs decides
  whose drive each car drive was — see the TRIPS invariant), v59 reversible retirement (`retirements` synced,
  `retirement_rows` the node-local undo record, `summary_inputs` synced,
  `entities.hidden_by`, `sources.retired_by` — see the RETIREMENT
  invariant), v58 `nodes` (synced node list; `agents::publish_self`
  every sync AND every 5 minutes from the agent runner — the hub runs no
  sync cycle of its own, so before 0.5.74 its entry aged from its last
  restart; the thinking lease reads it), v57 relay stamps (`synced_at` on every timestamp-synced
  table — see SYNC LEGS PAGE BY A LOCAL STAMP), v56 agent_directory, v55 agents (`agents` node-local, `governance`,
  `agent_tasks`, `agent_approvals` synced; `ask_log.tainted`), v54 friend groups (`friend_groups` + the
  node-local `peer_groups` cache — see the FRIEND GROUPS invariant),
  v53 `llm_usage.items` (runs of on-machine models
  — the embedder — are ledger rows: model `local:<name>`, no tokens,
  priced $0 by `pricing_for`; the monthly spend budget lives in
  daemon budget.rs — an ALERT at 80%/100%, never a cap, whose
  notification must not state the amount spent, the ledger being
  vault-gated), v52 scoped keys (`api_keys.grants` + the
  `key_requests` ask-then-approve queue — see the SCOPED KEYS invariant),
  v51 the iOS device-feed wave (design log 2026-08-16) — `location_observation`, THE unified
  location layer every geolocated source feeds (photo geotags
  backfilled + dual-written, CLVisit dwells via POST /v1/ingest/location,
  calendar venues, scan captures; UNIQUE(source, source_ref) = per-source
  idempotency only), clustered per closed day by the `visits_finalize`
  pass (daemon visits.rs: ~100 m grown by accuracy, ≤20 min gap; a lone
  photo is NOT a visit — dwell or ≥3 obs over ≥20 min, AND at least one non-calendar observation unless the owner's synced `visits.calendar_alone` is on (default off since 0.5.71; Integrations → Phone & tablet; the `visit_rule` envelope rides the operational mirror BOTH ways, LWW by its stamp, a tie goes to off). Calendar-only visits the setting counts mint as `visit:<day>:c<n>`, so a node's setting never moves a sensed `visit:<day>:<n>` ref; visits the pre-0.5.71 rule minted from a calendar entry alone are withdrawn once on every node (`withdraw_calendar_only`: superseded by the id of `visit:<day>#calendar-only`, begun by the first pass run with the setting off — a start that syncs; episodes-rowid watermark). Switching changes later days only) into `visit`
  episodes citing every contributing source — cross-source dedup happens
  at CLUSTER time, never by trusting client keys; `visit_day` is the
  minted ledger (photo_day precedent, superset guard, `visit:<day>:<idx>#r<n>`
  supersession, shrunken re-clusters absorb via supersede_stale_visits;
  visit_day itself deliberately does NOT sync — nodes re-cluster synced
  observations and converge); `contact_card` (the identity backbone:
  latest card per CNContact key, LWW peer leg /v1/sync/contacts, applied
  into Person entities attribute-first + `contact_card` episodes,
  changed cards re-mint under #r<n>); `device_state` (source-GENERIC
  attention/presence interval stream — ios-focus first, the hpresence
  ember's app/idle spans can join the SAME stream later, Jon 2026-08-16);
  ingest endpoints /v1/ingest/{contacts,calendar,reminders,location,
  motion,media,scan,focus} (daemon live_ingest.rs; calendar claims
  source="ics" so live + .ics import dedupe on event UID; reminders
  upsert tasks under DETERMINISTIC ids tk_rem_<hash>, journaled,
  completion one-way; media mints media_play + Track/Artist/Show;
  ios-scan mints receipt/business_card/document with NO structural
  entities — it's in the extraction allowlist, the LLM pass mines Org/
  Person from OCR; motion mints `trip`); `ingest.device.scope=private`
  consolidation-state toggle vaults motion/visits/focus output; peer
  legs /v1/sync/{locations,device_state} (telemetry pattern) +
  /v1/sync/contacts (LWW); /v1/ingest/status covers all ten sources,
  batches log human refs; RLM tool `llm_usage {days?, ask_id?}` lets
  Ask introspect its own v50 spend when explicitly asked (blanket
  vault gate unchanged),
  v50 llm_usage (the token-accounting ledger — one
  append-only row per LLM API call from the daemon's `llm::call`
  wrapper, the ONE way to call the provider: purpose/ref/model/tier,
  input/output/cache tokens, latency, status; tokens are stored truth,
  cost computed at read from provider::pricing_for + `llm_pricing`
  config overrides; peer-synced via /v1/sync/llm_usage on the
  telemetry-leg pattern; read surfaces /v1/llm/usage + /v1/ask/{id}/trace
  are BLANKET-vault-gated — 403 while locked, traces can quote vaulted
  content),
  v49 vec_chunks (the sqlite-vec ANN index behind vector_search —
  dual-write + coverage-gated cutover, brute-force fallback kept),
  v48 ingest_log (append-only raw-device-batch audit
  trail — /v1/ingest/health|photos append; read surfaces GET
  /v1/ingest/status + /v1/ingest/recent, keyless-loopback-or-read-PAT,
  the iOS top-to-bottom ingestion check),
  v47 photo-location union + THE SUPERSESSION PATTERN
  (photo_point: durable per-photo store keyed
  `<unix-capture-secs>|<filename>` — the identity BOTH the Mac
  Photos.sqlite scan and the iOS geotag stream can see, so they UNION
  instead of duplicating; photo_day: the minted ledger (count +
  keys-hash) the photos_day_finalize pass reasons from;
  episodes.superseded_by + grants.updated_at; peer legs
  /v1/sync/photos (point union — the Mac scan lives on the laptop, the
  phone posts to the tenant, neither alone holds the union) and
  /v1/sync/sharing (grants + item shares LWW by updated_at — ONE
  sharing posture editable on any of a user's own nodes, enforced
  wherever the friend actually connects; friend KEYS stay node-local)),
  v46 granular friend sharing (store/sharing.rs — the
  friend surface's consent matrix: grants row `__default__` = the sharing
  TEMPLATE with LIVE inheritance, per-friend tri-state overrides in
  grants.sharing JSON; `shared_items` = explicit per-item shares that
  punch through the matrix (journaled, peer-mirrored; grant ROWS sync
  via the v47 /v1/sync/sharing leg — only the friend KEYS are
  node-local);
  classes episodes/tasks/notes/relationships/profile;
  `effective_grant` resolves template∪override at READ time — private
  never grantable/shareable, a privacy relabel silently retracts a
  share; the ONE friend write is `friend_toggle_checklist` on
  collaborate shares, toggle-only, text-verified, actor friend:<name>;
  connecting seeds a Person + declared friend relationship from the
  peer's profile card via the stable `brain:<name>` handle claim,
  idempotent + retroactive; RLM handles ntasks/nrels/nnotes/nnote/
  noffer/sharing),
  v45 idx_episodes_fts_rowid (the reverse FTS join index — see the
  perf invariant below),
  v44 health_sample (durable live-HealthKit sample
  store for the iOS companion's POST /v1/ingest/health — PRIMARY data,
  uuid-keyed idempotent, aggregated into health_day episodes by the
  health_day_finalize consolidation pass through the SAME
  apple_health::DayTable as export.xml, converging on the shared
  day:YYYY-MM-DD source_ref, first-writer-wins),
  v43 op_journal (the operational durability journal —
  append-only, content-bearing; see the OPERATIONAL DURABILITY invariant
  below ),
  v42 plugins registry + plugin_kv (the plugin
  contract — see docs/plugins.md SHIPPED summary: sidecar processes
  with scoped PATs, DEFAULT-DENY route ceiling in daemon plugins.rs,
  daemon-mediated storage under ~/.hearthloom/plugins/<name>/,
  /v1/sync/plugins peering leg for mirror-sync'd plugin data,
  manifest-declared UI (top-nav/Visualize/hamburger/Desk widgets/
  ui.card links, `dial: true` mounts the core Dial above the sandbox
  and streams {from,to} via postMessage) rendered in
  sandboxed iframes with a 12h plugin-ui token — plugin JS NEVER runs
  in the dashboard origin; manifest also carries placement
  local|cloud|any, runner single|per-node (per-node skips the
  __runner lease), sync mirror|local-only, and config[] (declarative
  settings the card renders into the ember's config KV); an ember
  REGISTRY is any server speaking the registry protocol (Hearthlaunch is
  one), configured by `HEARTHLOOM_EMBER_REGISTRY` (`public` = the public
  registry) and OFF by default — the update channel and the sign-in relays
  have their own settings (`HEARTHLOOM_UPDATE_CHANNEL_URL`,
  `HEARTHLOOM_RELAY_URL`); all three fall back to the older
  `HEARTHLOOM_REGISTRY_URL` (hearthloom-core `registry.rs`), so never read
  that variable directly; CLI installs verify sha256 + Ed25519 signatures; reference
  plugin: https://github.com/metavert-io/hpresence),
  v41 private-id partial index (`idx_episodes_private_id`
  — vault guards over episode_entities aggregates are `episode_id NOT IN
  (SELECT id FROM episodes WHERE scope = 'private')`, never a correlated
  NOT EXISTS into episodes: the correlated form probes the whole episodes
  table per outer row — 36s+ per /v1/stats call on the tenant, the
  2026-07-19 wedge), v40 backlog partial indexes (scope/extraction/
  embedding candidate queries were O(record) full scans — each index's
  WHERE matches its query VERBATIM; don't reword one without the
  other), v39 extraction_verdicts (the verdict ledger — links regenerate from tier-stamped verdicts; replication via /v1/sync/extractions + extraction.applied bus topic; supersession diffs enable tier re-runs; apply marks extracted = single-spend across peers; tri-class LLM failure handling + llm.blocked state; design locked design log 2026-07-17), v38 notifications (the queue: hints never data, upsert by origin+dedupe_key, notify PAT scope, link allowlist, two-way peer exchange + notification.created bus topic; the provisioner control plane + killswitch live in daemon provisioner.rs — HEARTHLOOM_PROVISIONER_SECRET machine env, HMAC purpose=control above ALL PATs, 402 + allowlist while active; design locked design log 2026-07-16), v36 note_links (wiki-links) + note_neighbors (the
  resonant lane) + lint_findings, v37 entity_renames (append-only rename
  audit trail — carries TYPE + both names because entity ids differ
  across peers; the operational mirror REPLAYS it on the receiver by
  (type, from_name), the relationships_by_name precedent; renames go
  through `rename_entity` BY ID, which refuses a taken same-type name:
  that's a merge, not a rename),
  v4 scope_classified, v5 extracted, v6 ask_log, v7
  sources registry, v8 privacy_rules, v9 ask_log.sensitive, v10
  ask_log.thread — multi-turn conversations, v11 location_points +
  episodes.location_scanned — the Atlas index, v12 episodes.fts_rowid,
  v13 edge strength backfilled from edge_provenance — assert_edge
  increments it; never add rankings on unwritten columns,
  v16 tasks.tags (hashtag capture: #urgent/#important order, #daily…
  frequency, #checklist/#workout kind, #template-name binds a form,
  #today/#tomorrow due date),
  v17 notes views counter, v18 notes origin (importers — and the WRITER, `NoteWriter`: `hearthloom` = the owner, `agent` = an agent (MCP commits, `agent:` actors, an owner's note an agent edited — permanently), `loom` → agent, anything else imported; snapshots carry trust self|agent|imported, `derivation_for(source, trust)` is `declared` only at trust self, and mentions in non-owner notes link existing entities only), v19 notes.kind
  (templates are notes), v20 relationships (predicted-then-confirmed
  kinds, me detector), v21 note_mentions (@[Name] pick-to-link index;
  settle snapshots carry mentions into the graph), v22 task_mentions
  (same pattern for task descriptions; reindexed on add/edit),
  v23 social_connections (network friend lists as a REGISTRY, not
  entities — a friend list is a claim, not evidence; the merge-candidate
  scan is evidence-gated: zero-episode persons never enter the feed),
  v24 semantic_pairs (the Galaxy's comets: cross-source nearest-neighbor
  episodes from existing chunk embeddings, recomputed at idle — top
  entity-rich episodes PER SOURCE, substance-filtered; a global notable
  feed is all chapters and pairs nothing),
  v25 social_connections detail (company/position/handle — what the
  network knows about each name; LinkedIn fills all three),
  v26 notes_index.origin_ref (source-native id — Notion page-id — so
  note re-imports UPSERT: changed pages update, nothing duplicates;
  embedded IMAGES are preserved under notes/media/<page-id>/ and served
  by the vault-guarded /notes-media route — the one rich-media
  exception; other media stay [media: name] placeholders),
  v27 nullable note dates (a dateless source imports as NULL — an
  honest unknown that sorts OLDEST under recency; created-only sources
  get modified=created; native notes always stamp now),
  v30 api_keys (PATs: SHA-256-hashed scoped bearer tokens, secret shown
  once, revoke = timestamp; ☰ → API Keys mints them; enforcement in
  http.rs auth_middleware — loopback stays keyless unless
  HEARTHLOOM_REQUIRE_KEYS=1, but the /brain manifest surface requires
  scope `read` ALWAYS and serves the vault-LOCKED view ALWAYS via
  store/brain_fs.rs, whose queries hardcode the private exclusion —
  never swap them for vault-aware readers),
  v31+v32 users+sessions (the login layer, store/auth.rs: argon2id
  admin keyed by EMAIL (v32; lowercased, validated — the same key
  a provisioner's issuer tokens use as `sub`),
  hashed session tokens in an HttpOnly hl_session cookie; THE POSTURE
  RULE: auth is required iff a user row exists — scripts/bootstrap.sh
  creates the admin (stdin, never argv) and the door locks in the same
  gesture;
  HEARTHLOOM_AUTH_OVERRIDE=open is the lost-password escape hatch,
  HEARTHLOOM_TRUSTED_ISSUER_SECRET enables a provisioner's HMAC login;
  --remote posture = HEARTHLOOM_HOST=0.0.0.0 + TLS at the edge),
  **v14 the epistemic ledger + reasoning layer**: episodes.derivation
  (observed|declared|inferred — inferred must cite evidence; Ask can
  filter to facts-only), self_model (propositions per sphere/kind,
  origin declared|inferred, Tend-gated), standing_queries (decomposed
  intents + embeddings), opportunities, consolidation_state watermarks,
  entities.declared_importance (0-3 tier — outranks evidence counts in
  top_entities/traverse_top/notable),
  **v15 the productivity layer**: tasks (plain|checklist|workout|form,
  recurrence, soft delete), task_templates, notes_index + notes_fts
  (notes are markdown FILES under ~/.hearthloom/notes/ — DB is index
  only), metric_points (derived, rebuildable), goal columns on intents
  — tasks/notes/goals are OPERATIONAL tables (mutable, the intents
  precedent); completion/settling mints episodes: sources desk/notes/
  codi → derivation declared),
  store (incl.
  the vault — runtime
  lock state on `Store`, see privacy invariant below), config
  (`${VAR:default}` YAML + `~/.hearthloom/.env`), provider trait (Anthropic
  default), local ONNX embeddings, BRAIN.md generator (self-model section
  renders confirmed propositions first, private sphere excluded always)
- `crates/hearthloom-adapters` — git, ICS (recurrence is hand-written on
  purpose: read the decision note at the top of `ics/rrule.rs` before
  proposing a library), mbox (streaming; `LabelFilter`
  over `X-Gmail-Labels` — Spam/Trash always dropped, kept episodes record a
  `labels:` preamble line; the first From/To/Cc name the people, as the
  archive index reads them; mail with only an HTML part keeps its links'
  and images' targets after the text, a `links:` block — capped like the
  text, a target the room leaves out keeping its host, so a domain rule
  made later still finds the memory (hosts have a room as large; a message
  with more than it holds is drafted private, and the mail repair's
  corrected copy of one ends private); every mail import (Gmail
  pull and re-read, inbox, the detached mbox run — `ingest_batched_checked`
  —, mail repair) also checks the privacy rules over the whole decoded
  message, `mbox_text::rules_match_message`, and drafts it private on a
  match: a rule matches the memory as it matches the archived message.
  That label, like the hosts-left-out one, lands on the NEW memory only,
  never on a copy stored before under the Message-ID (the Gmail pull and
  re-read, the inbox and the detached run pass no such draft to
  `label_private_on_reimport`): the stored text is cut and leaves parts
  and headers out, so what made the message private can lie where no
  comparison with it reaches, and other mail written under a known
  Message-ID compares the same there. Only an import asked to be private
  (`--scope private`) moves a stored copy into the vault, and only one
  with the same date, sender and text (`same_mail_stored`,
  `same_mail_text`: the header lines and text equal but for the `labels:`
  line, the stored copy allowed to lack the `links:` block; a copy an
  earlier version left encoded counts through its repair's corrected copy.
  A Message-ID, date and sender are the sender's choice, and other mail
  under a known one must not vault it). A rule made after the import sees only the stored
  text — what the cut left out past a host it doesn't), chatlog
  (Claude/ChatGPT, owner-aware via users.json), claude-code, iMessage, Apple
  Photos (location trace), Chrome history, **Substack** (archive API, works
  on custom domains), **apple-health** (export.xml streaming scan — raw
  samples are NOT episodes: one `health_day` aggregate/day + per-workout/
  ECG/clinical episodes, source-priority dedupe, Device entities per day so
  Ribbons shows coverage gaps; numbers go to the vquery sidecar),
  **facebook** (extracted DYI dump at ~/.hearthloom/archives/facebook —
  structural only, mojibake repair (latin-1-masked UTF-8) on EVERY
  string: fb_post (place tags → Place entities + `[HH:MM] name
  (lat,lon)` lines the location index parses — `parse_location_lines`
  reads ONLY photos, `fb_post` and the visit's canonical last line, and
  only lines that open `[HH:MM] ` and END with the pair; third-party
  titles/places are written one line (`hearthloom_core::one_line`) so
  none can forge such a line. A new parser of stored bodies must follow
  the same two rules), fb_album, fb_message
  (thread-day bundles; DM partner always an entity w/ facebook:slug
  attribute, group members only at ≥5 msgs — the casual-connection
  guard), fb_event (RSVP ≠ presence: no location points), fb_group,
  fb_profile (your emails/phones → identity attributes); the 3k friends
  LIST goes to the v23 social_connections REGISTRY, never to entities —
  materialize via /v1/connections/materialize or by real interaction),
  **linkedin** (extracted export at ~/.hearthloom/archives/linkedin —
  own RFC-4180 CSV parser, no csv crate: li_position (career spine,
  dated at start, employer Org entities)/li_education/li_honor/
  li_publication/li_event/li_article (authored HTML → text)/li_profile
  (emails → identity attrs); the ~30k connections → the registry WITH
  company/position/email detail (v25) — the richest disambiguation any
  network exports; built to absorb LinkedIn's later FULL export through
  the same source_refs);
  adapters emit `EpisodeDraft`s and never touch the store
- `crates/hearthloom-daemon` — axum HTTP API + stateless streamable-HTTP MCP
  at `/mcp` (five memory tools: search, fetch, traverse, recall,
  propose_memory — each with annotations, `instructions` in `initialize`,
  `structuredContent` on every result —
  plus the fixed coordination set inbox, send, board, which only an
  agent's key sees, as its clearance allows; see COORDINATION; and `tasks`,
  the to-do list: "The to-do list is where agents are asked for work");
  consolidation loop (source refresh ≤1/20h, location backfill,
  embeddings backfill, intents, daily LLM digest, scope classification,
  entity extraction, monthly CHAPTER headings — kind=chapter episodes,
  inputs hard-exclude private, Dial weight 100 — plus the 2026-07-09
  reasoning passes: intent decomposition (standing_queries + embeddings;
  run_intents matches FTS + semantic legs), cascades (fresh matches ×
  entity/temporal/place/semantic-LITE — never vector_search, it loads
  every chunk embedding — → kind=cascade episodes; explicit non-private
  everywhere), self-model growth (digests+chapters → proposed
  propositions, Tend-gated, ≤6/cycle, backlog cap 12), opportunity scan
  (confirmed seeking × new observed episodes, embeddings only, local),
  note settling (48h-quiet actives snapshot kind=note), merge candidates
  (shared whole name token REQUIRED + embedding ≥0.88 — name embeddings
  alone cluster all person names; see design log 2026-07-09) — and
  BRAIN.md);
  **the push bus** (`bus.rs`, 15b SHIPPED 2026-07-15 — notify-then-fetch
  event HINTS, never data: GET /v1/bus/stream (SSE, Last-Event-ID replay
  ring 256/24h, `resync` past the gap) + POST /v1/bus/publish, both peer
  scope; `touch()` hooks on Desk/goal/note/relationship/selfmodel/project
  writes → operational.changed, rename → entity.renamed, scope/privacy
  (an import that moves a stored copy into the vault too,
  `local_import::vault_stored_copies`) → privacy.changed, a node's own
  row → nodes.changed (0.5.99,
  `agents::publish_self`: only when `announce_fingerprint` changes, ≤1 a
  minute — keep readings that change by themselves (free space, archive
  sizes/dates/progress, `last_seen`) OUT of the fingerprint, or every
  publish becomes a hint and nodes wake each other); EVERY hint (and resync) triggers one debounced
  sync_once, single-flighted with the 5-min tick via automation key
  `peer-sync-early`; 404/405 → poll-only feature-detect both directions;
  willingness filter `bus::offered` at fan-out — friend grants slot in
  there with federation; notes in the design log 2026-07-15);
  inbox drop-folder watcher (`~/.hearthloom/inbox/` — zips, mbox, ics,
  conversations.json, Finder-dragged chat.db/Photos.sqlite; zips AND tgz
  unpack in-process writing only plain files and folders inside the
  folder, within `unpack_budget` (what the temp and home disks can spare
  less 1 GB, counted as written for a tgz); staging an export into
  `archives/<key>` refuses a tree with links/special files
  (`downloads::only_plain_files`) and holds the run-now import's
  single-flight key (`downloads::import_claim_key`), so a folder is never
  replaced while its import reads it); an owner's import that reads a
  record as private (ChatGPT "do not remember", or `--scope private`)
  relabels the copy stored before (`Store::label_private_on_reimport`:
  label only, into the vault only; never for a peer's or another key's
  batch, nor for mail a privacy rule or the hosts' room made private — see
  the mbox adapter above; a flagged conversation counts even when no draft is made of it —
  `openai::read_export`/`chatlog::read` report every flagged one, so a
  kept branch with no turns still vaults what an earlier reader stored;
  every copy of a day — a growing source's or a photo day's — goes in
  under the import's stamp, however recently one was taken out, and the
  copies the record's label reaches count as moved;
  a few hundred records per hold of the store; every owner's import path
  — `/v1/ingest`, `/v1/ingest/local` incl. the detached mbox and openai
  runs, the inbox (its mbox drops too), the Gmail pull and its label
  re-read — goes through `local_import::vault_stored_copies` (or
  reports the count up, the inbox), which sends `privacy.changed` — also
  when the apply itself moved the stored copies, a fuller copy landing
  private taking its day's with it (`IngestReport::private_copies`); a
  private commit is named under its repository's former addresses too,
  `local_import::private_refs`);
  `/v1/ingest/local` runs TCC-gated adapters daemon-side;
  **RLM deep-query engine** (`rlm.rs` — `hearthloom query`, POST /v1/query,
  SSE stream at /v1/query/stream; ≤8 rounds over search/recall/traverse/
  read_episode/guarded-sql handles, plus read-only vsearch/vfetch when a
  virtual source is registered, and the owner's roster handles
  agents/agent/board (`agents/coordinator.rs`, Ask invariant (g)); every
  ask traced in `ask_log`; since
  2026-10-05: `{"calls":[…]}` batches ≤4 lookups per round, a local
  pre-search seeds round 1, `map {sql, instruction}` is the ONE depth-1
  fan-out (Low tier, ≤40 rows, ≤2/ask), citations are checked against
  the evidence, and friend handles sit behind the outbound gate — see
  the Ask invariants below);
  **virtual sources** (`virtual_source.rs` — HearthFS, `mbox` mail
  archives (`mbox_index.rs`: sidecar `<archive>.vidx.sqlite` next to the
  archive, byte offsets + from/subject/labels/date FTS; derived and
  rebuildable, NOT the substrate db, so law #4 is untouched; register
  rebuilds it in the background when the size+mtime fingerprint is stale),
  and `apple-health` numeric sources (`health_index.rs`: samples + daily
  rollups sidecar; **vquery** = read-only single-SELECT/WITH SQL handle
  for the RLM + `GET /{name}/query`; vault gate is coarse —
  `source_has_private` locks the whole handle if any episode of the
  source is private);
  magic-path, plain-dir, or mbox-file mount, `POST /v1/sources/virtual`
  register, `/{name}/search`, and explicit `/{name}/promote` = materialize
  on demand with origin+fetch-time provenance (promoted mail parses
  Subject/Date → kind=email), untrusted → quarantine-first);
  **inbox watcher refuses mbox > 250MB** — full Takeouts go through the
  filtered pipeline (`hearthloom ingest mbox <file> --include-labels …`,
  runs daemon-side detached), never unfiltered through the drop folder;
  **embedded dashboard** (`assets/` — index.html, app.css, app.js,
  constellation.js, vendored three.js) served at `/` — NEW asset files
  must be registered in `dashboard.rs`'s include_bytes! table or they
  404 (desk.js learned this)
- `crates/hearthloom-cli` — `hearthloom` binary; talks HTTP, auto-spawns the
  daemon, falls back to daemon-side ingest when TCC blocks its shell; also
  installed at `~/.local/bin/hearthloom` (install.sh adds that to PATH).
  **Operator layer (0.5.13, ops.rs)**: `auth login|status|logout` (mints a
  CLI-owned admin PAT named `cli:<host>`, stored in the login keychain
  service `hearthloom-cli` keyed by base URL — THE fix for "sign in
  required" strangling curl/CLI work on an auth-locked node; every command
  sends it automatically), global `--url` (target the tenant; remote nodes
  never auto-spawn) + `--json`, `status` (one-screen node summary),
  `doctor` (the CLAUDE.md gotchas as executable checks: orphan daemons,
  launchd-runs-wrong-binary, CLI/daemon version skew, auth, model, WAL
  bloat, PATH), `task add`/`note new|list` (Desk capture), `key
  mint|list|revoke`, `vault status|unlock|lock`, `export` (needs unlocked
  vault), `sync [--now]`, `ember search|info|install|uninstall` (the configured
  registry, or `--registry`; install = sha256 +
  Ed25519 release-sig verify + counter-sig when present, then a scope
  prompt — the human gate survives; stages through the daemon's normal
  upload+install) + `ember validate|pack|list|logs` (dev loop),
  `ember install <folder|zip>` (0.5.84, cli embers.rs — unreviewed, the
  same consent screen; `--yes` + `--grant <scopes>`; an upgrade keeps
  held scopes and WITHHOLDS new ones unless granted — never grant what
  nobody named; exit codes 0/3/4/5/1 and the `--json` `status` strings
  are a contract scripts (minidash) depend on: don't renumber them),
  `ember enable|disable|config`, `ember rollback|pin|unpin` (0.5.102: one
  version back is kept as `pkg.prev`, staged to install again through the
  usual consent — never in place, never as a signed release; a pin makes
  `ember update` pass it by), `ember contributions [--search]`, `mine list|add|remove` ("this source is
  mine", v68 — `add` needs the vault unlocked), `agents clearance
  [<agent>] [--memory all|compartments|none] [--compartments …] [--talk
  …] [--boards …]` (v74, cli clearance.rs — owner + vault open), `agents
  charter|envelope|secret|chain` (v75, cli charters.rs — owner + vault
  open, `chain` owner only; a secret's value comes from stdin, never
  argv), `orders list|show|add|edit|pause|resume|run-now|approve-procedure|
  inputs-changed|rm` (v78, cli orders.rs — reads owner, changes owner +
  vault open; `approve-procedure` shows the new commit's files and line
  counts unless `--yes`, `rm` asks for `--yes`), `inbox [read|ack|approve|
  refuse <id>] [--agent …] [--held]`, `send <agent> <text…> [--thread]
  [--settles]`, `board [list|show [--before]|new --compartment|add [--section]|decide
  <entry> approve|refuse|posted|dismissed|trim [--before]]` (v79, cli
  coordinate.rs — the owner's side of coordination through the HTTP API;
  `--json` everywhere), `agents roster [--json]`, `agents tell <agent> "…"
  [--instead-of gd_…]|memory <agent> [--remove|--restore gd_…]` (v91, cli
  agent_memory.rs — owner + vault open, reading too), `agents recipes list|new|draft|run` and
  `agents checks [answer]` (0.5.102, cli recipes.rs — a run as an order
  needs the vault open), `agents tools [list|add|remove|grant|revoke]`
  and `agents skills grant|revoke` (0.5.102, cli tools.rs — reads owner,
  changes owner + vault open), `connections list|add|show|sees|preview|key|revoke` (cli connections.rs — add and
  key owner + vault open, the key printed once; `revoke` asks for
  `--yes`), `agents sees|preview <agent>` and `connections sees|preview`
  (`--on kind,… --off kind,…`, cli sees.rs — reading owner, changing and
  the preview owner + vault open), `agents stop <agent>
  [--why …]|start <agent>` (v80, cli supervision.rs — the roster and a
  stop need the owner, a start the vault open too), `repair mail|calendar
  --file <ics>…|chatgpt --export <path>|health --export <path>|copies|
  photo-days|list|undo <run> --yes` (v69, cli repair.rs — owner + vault
  open; a dry run unless `--apply`, refused while a node of yours doesn't
  know repairs unless `--allow-older-nodes`; `undo` explains itself
  unless `--yes`; prints ids and short reasons, never
  content; `chatgpt`/`health` name an export on this machine that the
  node reads in place, so they refuse `--url`),
  `notify`, `logs -f`, `completions`. **A command that talks to a node
  builds its client with `Client::with_url(home, url.clone())`** —
  `Client::new` ignores `--url` (query and a dozen others did until
  0.5.84); one that reads this machine's files calls `local_only` and
  refuses `--url`. For agent shells: `hearthloom
  doctor` first when anything seems wedged; `status --json` for parsing.
- **Eval suites live in the data home, not the repo**: `hearthloom eval`
  runs `~/.hearthloom/eval/personal-eval.yaml` (retrieval checks; extend it
  whenever a new source lands), `--ask` runs `ask-eval.yaml` (the full Ask
  engine per question, REAL tokens, reports rounds/tokens/cost/latency —
  run it before and after any model, prompt or Ask-loop change), and
  `--suite <name>` any other set. The first run (and `hearthloom init`)
  copies the invented examples from `eval/examples/`. Real-life ground
  truth never goes in `eval/` (see `eval/README.md`).
- `scripts/install.sh` — binary + launchd agent install

## Dashboard (http://127.0.0.1:43278)

Settings (`#/settings`) is a eleven-category searchable directory, including
Integrations names and everyday synonyms. Focused editors live under
`#/settings/`: profile, privacy (directory), vault, keys, ownership,
diagnostics, appearance, background, devices, sharing, costs, system,
health, updates and setup. AI redirects to `#/integrations/ai`, its one
editor. Integrations keeps its menu position; its default is connected
items, attention first, eight per page. `#/integrations/add` is the
catalog; `imports/<source>` opens one of all sixteen imports. Connected
apps live at `#/integrations/apps`; `#/agents/connections` redirects there.
Legacy root links and former card anchors remain accepted. `configuration.js`
shares route parsing, focus, directory, disclosure and vault-region helpers. `settings-profile.js`, `settings-privacy.js`,
`settings-background.js`, `integrations-index.js`, `integration-imports.js`
and `agent-access.js` split the views without a build step. Access groups
retain their input nodes and mark unsaved changes. Never replace those
nodes just because a group closes or another save form succeeds. Leaving
unsaved agent access or global rules asks through the existing dialog. A vault
relock synchronously clears gated regions, including legacy Spend and Monitoring,
without replacing issued credentials, pairing codes or unrelated input fields.
In-flight reads from before a lock change must not repaint private data. Automation display fields use existing consolidation state:
`last_failed_at` stores only time, not possibly private error text;
`next_eligible_at` is a threshold, not a promised start time. Manual runs
still never move the scheduled run anchor.

"Embers at night" design system (native CSS tokens in app.css, dual theme
with contrast parity, serif display + mono data, no webfonts). Nav order
(Jon 2026-07-10: "Desk is now the dominant system"): **Desk (HOME —
default route + wordmark)** / Notes (full page #/notes) / Memories /
Relationships / Day /
Search + a **Visualize** dropdown (Loom, Orrery, Constellation,
Atlas, Pulse, Biography, Ribbons) + Tend; Privacy and the episode counter
live in the ☰ hamburger (counter → #/analytics, composition of the record
via chart-svg.js over /v1/stats kinds/derivations/scopes). **Canvas rule:**
absolutely-positioned canvases need explicit CSS width/height (replaced
elements ignore inset-stretching and fall back to buffer size ×dpr —
the constellation lower-right bug); verify canvas layouts at
deviceScaleFactor 2. **Loom** (loom.js, lazy — source-threads
streamgraph across the months; hover readout, click → Memories at that
month, legend rests threads). Views: Day
(source filter chips, expandable cards with rendered markdown + provenance),
Search, entity Dossiers, **Constellation — two altitudes** (#/constellation
with no focus = the GALAXY, galaxy.js: sources as suns on a ring, each
sun's most-cited entities as planets whose force layout hangs
multi-source people BETWEEN their suns — the bridges become visually
central; co-citation gravity lines; semantic comet pairs from v24
riding above the plane; dial = time-lapse of the galaxy forming; an amber NOTES sun floats
above the plane (live notes clustered by tags, tethered by lines to
@-mentioned people/orgs; click note→editor, sun→panel);
**clicking a sun zooms into its SYSTEM via a continuous camera flight**
(glide to the sun, swap scenes at arrival with the relative view
preserved; ascend = the ride home) (per_source=24
roster, ranked golden-angle orbits, all labeled, orbit threads;
background/Esc/◌ ascends); clicking a planet: Person → the person
MODAL (stay in context), else → Memories prefilled q=name (+source
inside a system); /v1/galaxy is two grouped
window-CTE queries + json_each co-citation, 10-min response cache keyed
by window+vault-state; a focus = the classic three.js 1–2 hop
neighborhood with "◌ whole galaxy" back — hard caps, never a global
hairball; orbit ⟲⟳/tilt/tour nav pad + arrow keys),
Ribbons (monthly evidence bands per entity), **Atlas** (canvas ember
world map over vendored Natural Earth land — no tiles/geocoder; points
from the v11 location index, hover→place, click opens the VISIT panel
(client-side stay-point segmentation: 25km/2d-gap; >14d runs or >20%
share = home-base anchor → stats + ±3d window, never monster lists;
stays picker; Browse handoff via window.__browsePrefill; Day view gets
a "part of visit" chip via sessionStorage hl-visit), time-lapse play
with fading journey arcs; atlas.js lazy-loads like constellation.js;
Google-Maps-as-configured-option deferred per the cloud doctrine in
the design log), **Desk** (desk.js, lazy — the PRESENT tense: tasks
with per-kind cards (checklist toggles, exercise logger, template form
fields), quick-add, backlog, goals rail (intents grown up: create /
achieve / let go, decomposed-query chips, fresh-match links), notes
rail + slide-over markdown editor (optimistic-lock save, archive =
snapshot into the record); completing a form-template task with
note_on_complete offers a prefilled linked note — the task→research→
note loop; @ in task fields uses the shared pick-to-link typeahead from
notes.js — descriptions render @[Name] as mention links),
The Desk landing view is bounded: capture, 3 decisions (exact remainder),
5 next tasks, 3 projects, 2 updates, 3 note links. Full tasks at `#/desk/tasks`
keep completion, checklists, workouts, forms, filters and recovery; named
Desk links open projects, goals, updates, mail, shared work and ember widgets.
`open_tasks_today` / stats `tasks_due` count only dated open tasks due today
or overdue (`#today` assigns a date); undated tasks follow due work.
Agents opens with decisions and one roster. `#/agents/decisions` pages through
action approvals and held messages; the existing owner-only list APIs accept
an offset. Approval privacy filtering precedes the page limit and count. Its `#/agents/<id>` routes have
Work, Tasks, Messages, Memory, Access & rules and Setup; separate named routes hold schedules,
messages, runs, recipes/tools, connected apps, global rules and adding agents.
`supervision.js` renders bounded summaries without deciding or marking them
seen. `dialogs.js` contains dialog focus and returns it on close.
**Relationships** (relationships.js — evidence-tiered directory
you/inner/active/drifting with everyone/people/orgs chips (?type= gives
orgs their OWN tiers — people's citation volumes crowd them out of
shared caps) + a server-searched "beyond the tiers"
section (the filter must find ANYONE the record knows, not just the
loaded top), ghost-skeleton while loading, per-row email/phone handle
for same-name disambiguation, predicted-kind chips ✓/✗, declare select
with "is my…"/"was my… (former)" optgroups (former = declared confirmed
+ ended in one gesture; partner/parent/child are kinds, former spouse
is partner+ended; `contact` + the freeform note QUALIFIER — surfaced as
an inline input after picking a kind, rendered on chips as
`kind · qualifier` — covers cases like "accountant — since 2019"
without kind-list inflation), ✎ notes chip on EVERY row (0 notes → new
note prefilled with the linked @mention), ⋯ → merge panel: candidates
EXPAND on click (full attributes, episode count, latest evidence) and
only explicit buttons act — merge into this row / different person
(resolves Tend review distinct) / open their card / "merge into someone
else…" third-party redirect typeahead; already-merged-in list with
per-row UNMERGE; /v1/identity/merge accepts entity ids OR
exact names (the silent-failure bug: dashboard sends names)),
**person modal** (app.js openPersonModal — EVERY `#/entity/…` link
app-wide opens the dossier as a modal that keeps your place; boxed
`.pm-section` cards with EXPLICIT titles — relationship / "tasks
mentioning them" (before notes: time-sensitive) / "notes mentioning
them" / recent evidence — plus declare-with-qualifier and importance
stars; class `no-modal` or ⌘-click opts back into real navigation to
the full dossier page, which carries the same tasks/notes sections;
Search also has a live-notes leg above episode hits), Tend (merge reviews — rendered a
dozen at a time / quarantine
/ intents, badge in nav), **Memories** (nav label; routes stay #/browse — the workbench: faceted grids over
episodes/entities/identities/edges/sources, sortable columns, infinite
scroll, per-row + bulk scope correction incl. mark-private; the
episodes tab carries **the Dial** — dial.js, a fisheye drum timeline
that IS the from/to filter: momentum spin, pinch/ctrl-wheel time zoom,
semantic year→month→day tiers; labels are NOTABLE EVENTS
(GET /v1/timeline/notable — importance-ranked viewport top-K, the
map-label pattern; BM25 mode under search; hidden in motion, fade on
settle); Search mounts the same component zoomed to the hit span,
bucket-click → Browse handoff; Day view mounts it as the day-scrubber
(settle = navigate, span in sessionStorage); density from
GET /v1/timeline/histogram, vault-guarded), **Privacy**
(vault card + privacy rules + the notes card: vault/unvault whole
note ORIGINS — live notes AND their settled snapshots (a board's stay in
the vault); unvault re-runs
the rules, which always win; single notes vault via the editor's scope
selector; masthead 🔒 toggle), **Pulse** (pulse.js —
the oscilloscope: metric registry over vquery health series +
histogram introspective series, ticker playback past a fixed now-line,
odometer value, milestone flashes, compare overlay, compact dial),
**Biography** (biography.js — life-heatmap cover + year spreads:
chapter headings, radial year-clocks via vquery), **Rewind**
(rewind.js — masthead ▶ self-playing reel), **Ask Hearthloom**
(slide-in SSE chat over the RLM: **multi-turn** — follow-ups carry the
thread's prior turns as vault-guarded context, failed turns included so
"try again" works; history replays and CONTINUES whole conversations;
searchable infinite-scroll history with
permanent delete behind a styled confirm modal, debug
toggle default-off with humanized "alive" status, and **inline SVG
charts** — the RLM emits ```chart fenced JSON specs; chart-svg.js is the
ONE dependency-free renderer (bar/line/area/pie/donut/scatter/heatmap),
colors ONLY via --chart-* CSS vars for dual-theme parity), and the **first-run wizard**
(#/welcome — auto-entered on an empty brain; renders the UI admin
bootstrap ("protect this brain", auth-open non-provisioner nodes only,
POST /v1/auth/bootstrap), restore-from-export, identity claims, and the
Integrations cards mounted as steps via integrations.js exports
paintAnthropic/paintGmail/paintPair/paintEmbeddings + initHelpers — keep
those exported;
step numbers are computed, don't hardcode).

- **`confirmDanger({title, body, action, input})` takes the confirm
  BUTTON'S LABEL as `action` and resolves true/false** — it does not run a
  callback. `const ok = await confirmDanger({…, action: "delete"}); if
  (!ok) return; …`. Passing a function made the button show its source and
  do nothing: the Network page's revoke/disconnect were dead until 0.5.64.
- **Top-bar breakpoints (0.5.66):** the full bar needs ~1300px; ≤1340px
  tightens spacing, ≤1140px turns the primary nav into the ☰ drawer, ≤680px
  is the phone trim, ≤400px hides the wordmark text. Adding a nav item
  means re-measuring (Playwright: no element of `.masthead` past
  `innerWidth`, widths 320–1600) and raising 1140 if needed.
- **Ask recipes** are `kind='recipe'` notes tagged `#ask-recipe` (title
  = chip, body = the question) that only the ☆ button makes
  (`askSaveRecipe`). The store refuses kind=recipe unless origin is
  `hearthloom` and turns a recipe back into a plain note on an agent's
  edit; the panel shows and runs only kind=recipe + origin=hearthloom
  (`isRecipe`, re-checked on click) — a tag alone (an import, an agent's
  note) never makes a chip: a chip's body is sent as the user's own
  words. A question asked with the vault open saves as a private note.
- **CSS `hidden`-attribute gotcha** (fixed bug — don't re-break): the Tend
  nav badge is toggled via the HTML `hidden` attribute (`el.hidden = !count`),
  but `hidden` only sets `display:none` at the UA level — any element with an
  explicit `display` (e.g. `.navbadge{display:inline-block}`) silently
  overrides it and the element shows *always*. Every such element needs a
  companion `.foo[hidden]{display:none}` rule. Badge counts
  `review_pending + quarantine_pending + propositions_pending +
  opportunities_pending` (NOT intents).

## The to-do list is where agents are asked for work (v85)

The Desk's Next actions, `hearthloom task` and the MCP `tasks` tool are ONE
list. The owner asks for work there and it stays until it is done. Before
adding another place to ask for or watch agent work, use this one. How to
find it from outside: the tool's own description and `initialize`'s
instructions (MCP), `hearthloom task --help`, docs/cli.md and
docs/agent-surface.md; keep all of them true when a mode changes.

| | the owner | a key with tasks access | an agent's key |
|---|---|---|---|
| MCP `tasks` modes | list, get, add, done, give, take_back | list, get; with write add, done | list, get, add, start, done, not_done |
| sees | everything | whether an agent has a to-do, never which | what the owner gave it, and tasks agents made that it made or was given |
| CLI | `task add/edit/list/show/propose/give/take-back/dismiss/done/reopen`, each with `--json` | | |
| HTTP | `GET /v1/tasks`, `GET /v1/tasks/handoffs`, `GET /v1/tasks/proposals`, `GET …/proposals/{id}`, `POST …/proposals/{id}/start`, `POST /v1/tasks/{id}/give`, `/take-back`, `/dismiss`, `/complete`, `/uncomplete` (hand-over and proposal routes, and any on an `ao_` id: owner only) | `/v1/tasks`, `POST /v1/tasks/proposals` | |

Whoever may add a task may suggest one for an agent: `add` with `for_agent`.

Rules (`agents/handoff.rs` is the only writer of `tasks.handoff`, bar core
`uncomplete_task`, which marks a reopened one let go of;
`mcp_tasks.rs` the tool; `assets/handoff.js` the rows, tabs and dialog):
- THREE PARTS, by whose turn it is: Mine, With agents, Agents' own. One row
  per request: agents' talk about a to-do shows inside its row (`steps`), a
  standing order's runs are one row, and agents never add rows to Mine.
- Whatever needs the owner comes back to Mine (failed, refused, NOT DONE, a
  check to answer). An approval stays in "Needs your decision".
- A RUN THAT ENDED IS NOT WORK DONE. Every brief ends by asking for DONE or
  NOT DONE; NOT DONE returns the to-do. `done.decides` says whose word closes
  it: `agent` (shown as "says it's done", never "checked"), `file`, `me`.
  An answer that begins with neither closes nothing: the owner looks.
- The owner's tick ends it: an agent still at it is stopped (`ticked`). What
  Ask chose counts only for the hand-over it was asked for (`turn`); come
  too late, it is stopped.
- ONE NODE CLOSES IT, the one it was given on, on its runner's tick
  (`settle`). The memory it leaves names the agent and carries agent trust
  unless the owner confirmed it. What the owner reopens stays open.
- ITS ROW NAMES EVERY RUN IT WAS GIVEN FOR (`job`, and those before in
  `earlier`), so that what puts the to-do in the vault puts them all away. Core
  `TODO_RUNS` is THE reading of it; a new writer of `handoff` keeps `earlier`.
- The agent's rules, approvals and daily limit apply as to any task. `give`
  over MCP is tainted and held (`hand_over_held`): it ALWAYS waits for the
  owner's OK, the taint rule off or not, never goes to Ask
  or a connected app, and doesn't change the dialog's default.
- A CONNECTED APP can be given a to-do though Hearthloom never runs it: it
  waits until the app calls `tasks`. Never a private one, never a file check.
- A LINE AND A NOTE (core `store/task_note.rs`, `split_task` THE one splitter).
  Make a task with `add_task_text`, never `add_task`, unless its words must stay
  as they came (a phone's reminders). A longer row from before is never
  rewritten by reading it. Answer a task over HTTP or MCP through `TaskReach`
  (daemon `task_words.rs`): a key that may not read notes is told of none. A
  goal's note is stored by the goal's id, never its name. A page draws a task's
  line with `taskLine`, the owner's note with `report(text, ownWords)`, anyone
  else's with `report(text)`, and keeps what is typed in a variable, never only
  in the page: on `hashchange` the old page may already be gone.
- A TASK'S NOTE GOES WITH IT (core and daemon `given_note.rs`), to an agent that
  may read nothing of the record too: the owner chose to send it. Its words go in
  the brief and nowhere else, never in `request`, `tasks.handoff`, a label or a
  log line. NEVER ONE IN THE VAULT, however open. Read by the owner (`Seen`, whose
  version must match) or written by the owner: no taint; else tainted and held.
  Its label, `given_note`, passes `flow_check` in `Channel::Brief` alone;
  `labels_read_again` makes it private once the note is put away or gone, and
  `brief_at_dispatch` then takes out the note and lets the task go. A host must
  publish `roles.agent_given_note` to get one. A brief too long with its note is
  refused, never cut (`TASK_BRIEF_CHARS`). Once its note is put away a card read
  with the vault shut closes (`brief_closed`), and nobody says yes to it until the
  vault is open. Ask's question never holds the note. ONE THAT ISN'T ON THE HOST
  YET, the task having come first, is waited for a while (`on_its_way`, `COMING`)
  before the brief is checked: until then its absence doesn't mean that the owner
  put it away.
- WORK SUGGESTED FOR AN AGENT (v92, `agents/suggested.rs`) waits under "Needs
  your decision", on nobody's list and never in quarantine. Every door makes it
  with `suggest`, a row of `agent_todos` under its maker's caps:
  `propose_memory` and `/v1/propose` (kind `assignment`), `for_agent`, the
  route, `task propose`.
  THE ANSWER NEVER TELLS whether there is such an agent or what it may do: the
  name is kept as written and looked up only for the owner. NOTHING STARTS BY
  ITSELF, whatever the agent's rules. THE OWNER'S WORDS ARE THE ONES THE OWNER
  SAW: a card shows the line, so a line alone starts at once; for more, `start`
  wants the digest of what was shown (`seen`) or the owner's own words in its
  place. A REFUSAL CHANGES NOTHING: what could refuse is asked first
  (`handoff::check`), then its end and the owner's task are one transaction,
  then `handoff::give`. One that came of the vault shows, counts and is answered
  only with it open, its bell says nothing and its note stays there. Who suggests is the server's to
  say; only the owner's own sign-in gives a name, and without one it is "a
  program", never the owner.
  ON THE PAGE (`jobCard`, `drawJobs`) it shows as it was written (`linked`),
  never through `report()`, which leaves out what it has no place for. A
  proposer's words stand in quotes or under "What X wrote", never beside ours.
  After an answer the focus goes to the next card, never to its Start.
  Approvals come first, since a run waits on each; the Desk keeps one of its
  rows for suggested work.
- A proposed MEMORY may read like work too: saving it says "Saves a memory.
  Nothing will run.", and `reads_like_work` only decides whether its card also
  offers the dialog (`openGive` with a `make()`, resolution `todo`,
  `Store::proposal_to_todo`): the to-do is made when the owner presses Give, and
  its hashtags set nothing. WHAT THE CARD AND THE DIALOG SHOW IS WHAT THE TO-DO
  WILL HOLD: core `proposed_work` is THE one reading of a proposal as work, and
  its answer travels as the card's `work`; never build those words in a page. The
  note goes to the agent as a given note, held against the one that was shown.

TASKS AGENTS MAKE (v86; `agents/own_tasks.rs` is the only writer; core
`store/own_tasks.rs` the table `agent_todos` and the caps). MCP `tasks`
mode `add` with an agent's key; ids start `ao_`:
- A TABLE OF ITS OWN: everything that reads `tasks` (keys with a grant,
  friends' shares, nodes not upgraded yet) shows it as the owner's list.
  Never put an agent's row in `tasks`; only `owner_takes` does, on the
  owner's click.
- They show in Agents' own alone and raise no badge, notification or
  question of their own (an approval still waits in "Needs your decision", and
  so does work suggested for an agent, above).
  What agents finished is ONE LINE PER AGENT in "Since you last looked"
  (`own_finished`); their runs are never in the digest (`RUNS_FINISHED`).
- FOR ITSELF: a note; it never starts a run. FOR `owner`: a proposal, theirs
  only when taken. FOR ANOTHER AGENT: a real agent task through
  `dispatch_held`, and only if the maker's talk list names the other and the
  other's clearance holds what the words carry (`may_go`, asked again by
  `may_still_go` right before the run). Tainted from the start, so it waits
  for the owner by default; from a connected app it ALWAYS waits, the taint
  switch off or not. Never to Ask, never to a connected app, never from a
  run born of the vault.
- THE WORDS ARE NEVER THE OWNER'S. They stay out of `request` (which titles
  the report), reach a model only fenced (`words_for_model`), and `list`
  leaves them out; opening one taints the reader.
- CAPS, in the transaction that makes one: `OPEN_TODOS` open and
  `TODOS_A_DAY` in 24 hours per maker, `TODO_DEPTH` deep. A refusal names
  the cap it met.
- WHO SEES ONE (`seen_by`, the only door to `list`, `get`, `start`, `done`):
  its maker, and the agent it is for once its work may go (approved, or the
  rules let it), then under that agent's own clearance. One born of the vault
  shows only to a run born of it, and a result from such a run puts the row
  there. A maker always reads its own note back; it still taints the run.
- Its maker, the agent it is for, or the owner ends it, no one else. The
  maker may only withdraw one that hasn't begun ("stopped", whatever it
  says), and learns how it ended, never what was said. `start`, `done` and
  `not_done` go through `decide_write`, as `add` does.
- ENDED STAYS ENDED: across sync an ended copy beats an open one whatever the
  stamps (`meet_in`), and `stop_ended` cancels its agent task, before a run
  too. Every cancel goes through `cancel_agent_task`, which denies the
  approvals waiting on the task in the same transaction.
- THE OWNER'S TASK AND THE END are one transaction (`agent_todo_take`), and
  an agent's words are never read for #tags.

WHAT THE OWNER TOLD AN AGENT (v91; core `store/guidance.rs` the table
`agent_guidance`, daemon `agents/memory.rs`, `assets/agent-memory.js`; "guidance"
in code, "Memory" on the page): how it is to work and what it is to know, in
front of every run.
- ONLY THE OWNER'S OWN WORDS. Nothing an agent, app, document or other person
  wrote gets in, which is why the section needs no labels and no flow check.
  An agent's own notes, if they ever come, get a table of their own.
- IT GRANTS NOTHING, and says so: nothing that decides access, approval or a
  recipient may read it.
- READ AS EACH RUN STARTS (`with_memory`, before `with_comms`), never stored
  with the job: what was said while a job waited counts, what was taken back
  doesn't. The job keeps HOW MUCH it had (`agent_tasks.told`), never the words.
  None for a fetch run (it has the web) or a procedure (no model). NOTHING A
  BRIEF QUOTES MAY PASS FOR IT: the section's tag is defused in every brief a
  model reads, whether there is such a section or not, and `with_comms` does the
  same for its own.
- THE OWNER WITH THE VAULT OPEN for all of it, reading too: on a node without a
  login a program on this computer passes for the owner, and an agent's shell
  could give itself lasting orders. ONE OTHER DOOR, adding and taking back only:
  the paired owner in that agent's own place (MESSAGING CHANNELS), where the
  provider says who wrote.
- REMOVAL IS A STATE with a later stamp, never a DELETE; a changed one is a new
  row (`replaces`). Rows go only with the agent (`forget_all`).
- THE NEWER HOLDS, by `created_at`, when it was said. So the same words said
  again, with something else said since, are a new row in place of the old one.
  Limits are counted in the insert's transaction.
- An older host gets it all once updated (role flag `GUIDANCE_ROLE`); until
  then it is kept and the page says so. Connected apps never run here, so they
  have none.
- THE PAGE keeps what is typed in memory only, across repaints and failed
  saves, and drops it with the lock; a save's answer clears only what was sent.
  The server sends the words as they were typed (Edit needs them so), and who
  shows them marks what can't be seen: the shell with `unseen::reveal`, the page
  with the `UNSEEN` of `words.js`, the set of core `unseen.rs`; change both.
- `governance.comms.note` is the older box for the same wish: shown only while
  it has words. Don't give it new uses.

WHAT AGENTS TELL THE OWNER (v88; core `store/agent_log.rs` the table
`agent_log`, daemon `agents/agent_log.rs`, `assets/messages.js`): one line per
moment of a run, kept and synced. The log sends nothing itself: `delivery` is
always `[{channel: "hearthloom", state: "kept"}]`, and what a messaging channel
did with a line is joined in as it is shown (`channels::deliveries`).
- THE FACTS ARE HEARTHLOOM'S. started, finished, didnt_finish and needs_you
  are written by `log_task` / `log_approval` / `log_message` INSIDE the
  transaction that changes the status. Any new place that changes
  `agent_tasks.status` must call `log_task`; applying a peer's page never
  does. The words are the start of the run's own final report (no model
  call); one that begins NOT DONE didn't finish (`says_done`, THE one
  reading of that word).
- ONCE PER EVENT, by the line's id (`al_<task>_started`, `al_<task>_end`,
  `al_<approval>`): a restart or a peer's copy is the same line. Leg
  `/v1/sync/agent_log` (LWW, relay stamp).
- An agent adds a `note` with MCP `tasks`, mode `tell`: decided as its other
  writes are (`decide_write`), labelled with what its runs took in, capped in
  the transaction (`TELLS_A_RUN`, `TELLS_A_DAY`).
- A LINE IS A COPY, and ONE FUNCTION decides who may read its words NOW:
  daemon `agent_log::shown` (the owner, or a reader by its access — for its
  own lines too; an agent answering in its own channel by whose line it is,
  `LineReader::knows_of`), on core `agent_log_standing` (the state of its run,
  report, to-do, labels and the privacy rules). Every reader goes through it: the
  page, card, CLI, Ask, `looks::look`, a replayed turn, and a brief — words
  taken from a line carry `LOG_WORDS`, which `labels_read_again` makes
  `private` once the line is put away. Never add a check beside it; what
  can't be told hides the line. Left out before the limit, never counted.
- UNTIL AN ENDED RUN'S REPORT IS HERE (`LogStanding::settled`, folded into
  `owner` and `others` in core `run_stands`, so briefs, replayed turns and
  channels follow) every line of that run is hidden from all but the owner with
  the vault open: the report can turn out to be the vault's. If it never comes,
  that stays so, and the open vault's page says why (`only_open`). Ends that are
  Hearthloom's own doing have no report to wait for.
- A report in the vault is hidden from everyone but the owner. With the vault
  shut they read its line only when the run says the report is there just to
  keep it from agents (`agent_tasks.report_kept`, set by `record_outcome`), no
  rule matches it and nobody moved it. A message's `sensitive` is decided when
  it is recorded, never when it is approved.
- HOW AN AGENT COMMUNICATES (`Comms`: detail, moments, note) says which
  moments are kept, how much of a report, and how to write it
  (`with_comms`, in the brief handed over, never stored). It must never grant
  an action, access or a recipient: which channel an agent's lines go to, its
  own too, is the channel's setting (`places`). Not kept: a moment turned off
  when it happened. Changing it needs the owner with the vault open.
- Kept `LOG_KEEP_DAYS`, by every node alike; an older line is refused from a
  peer, so there are no tombstones.

AN AGENT'S TASKS (core `store/agent_work.rs`, daemon `agents/work.rs`,
`assets/agent-tasks.js`):
- `run_end` is THE reading of how a run ended; list, counts and card go by it.
- WITH THE VAULT SHUT a task born of it, one whose to-do is there now and one
  whose request a rule matches are neither shown nor counted (`Hidden`, before
  the limit), and its own route refuses.
- WHAT A RUN SAID goes through `work::closed`, for the list and the card alike,
  which asks `agent_log_standing` about the run's whole text; never add a check
  beside it. A closed card leaves out all that could repeat it too: its brief,
  what it read and wrote, its decided approvals.
- A cost nobody recorded is unknown, never $0 (`budget::run_cost`, priced as the
  agent's budget is). `says` is a sentence for a person (`Job::sentence`); the
  runner's own notes never go on a page as they are.
- THE PAGE: rows, never a table. Going between the list and a task draws nothing
  again: app.js asks agents.js `stays()` first. A link to a run is
  `#/agents/<id>/tasks/<at_…>`, or `#/agents/runs/<at_…>` where the agent isn't
  known; never a search for an id. `tests/desk-agents/views.mjs` fails on a dead
  link, an id or a Markdown mark in sight.
- WHAT OTHERS WROTE GOES THROUGH `words.js`. An address in what was ASKED is a
  link (`linked`); one in what an agent WANTS TO DO never is (`marked`): pressing
  it would do part of the action before the answer.

MESSAGING CHANNELS (v89; core `store/channels.rs`, daemon `channels/`,
`assets/channels.js`, cli `channels.rs`; the owner's guide is
docs/messaging.md): lines of the log sent to the owner's own Slack, and what
the owner asks there answered (THE OWNER ASKS, below). The socket is open only
while a pairing code is live or answering is on.
- PROVIDER-NEUTRAL: a provider is an `Adapter` (`mod.rs`), and only
  `adapters()` names one. What is said, to whom, when and whether is decided
  outside it. A second one (`mock.rs`) keeps that true in the tests.
- WHAT MAY BE SHOWN is `agent_log::shown` with `Viewer::Channel`, under the
  channel's own clearance (an agent's choices, `none` until the owner picks),
  asked again right before each send. Hidden words: the title and a link. In
  the vault: nothing. Can't be told: it waits, then stays in Hearthloom. Never
  a check of its own here. A run that ended is told of only once its report is
  filed (`LogStanding::settled`). ASKED FIRST: a line that hasn't been through
  it is no reason for a count, a problem, a failure or a look at who reads a
  place. The rows can't be counted (`outbox_open`); `channels::counts` is THE
  count, the same with the vault open or shut.
- ONLY THE OWNER READS IT: `Adapter::audience` must find the owner and the bot
  and no one else, asked again before sending (kept `AUDIENCE_FOR`). It reads
  the provider's list to its end or refuses. Saving asks only about a place
  that is new, so showing less always saves.
- WHAT CAN'T GO HOLDS UP NOTHING ELSE: a place that fails waits alone
  (`hold_place`), and so does a message; only "slow down" and refused tokens
  hold the channel. A problem says which place it is about, if one. The one
  exception: while a message may have arrived, the rest of ITS thread waits
  (`outbox_next`), or a later one would begin the thread. It is given up an
  hour before they are (`LOOK_HOURS`).
- ONE HOST, the node the tokens were entered on; `mine` guards every write.
  Tokens are in `<home>/channels/<id>.sealed` (`seal_node`): never in the
  database, a log, an error, an export or a sync page. `Tokens` prints as
  nothing; a provider's error text is never passed on. Another node takes over
  only when the owner says so there; the old one then deletes its tokens.
  Entering and deleting them take turns (`Runtime::turn`), each reading the
  channel as it is then. REFUSED TOKENS (`ChannelProblem::tokens`, kept until
  a whole check passes, `channel_tokens_good`: a message that went proves
  nothing, and neither does a refusal of tokens replaced since, which
  `Tokens` tells by its number) offer "Connect again": the same workspace and bot keep
  everything (`channel_claim`), any other keeps nothing and is paired anew.
- THE OUTBOX HOLDS NO WORDS, one row per line and channel, whose id is the
  attempt key. `sending` is written BEFORE the request; a row found in it (a
  restart, no answer) is looked for in Slack by that key, from its first
  attempt (`tried_at`) to the last page, where it was sent (`root` while
  `sending`: the thread it went into, none at the top), before it is sent again. So: at least
  once, and twice only when Slack doesn't show one that arrived; a look Slack
  refuses never leads to a second send.
- NO REPLAY: pairing, resuming or changing who sends moves `since`; pause,
  unpair and disconnect drop what waits. Dropped is `kept`, never `failed`.
- AN AGENT'S WORDS go in `plain_text` blocks only, never as Slack markup, with
  secrets redacted and links not unfolded.
- THE OWNER ASKS (v90; `channels/ask.rs`, `ask_since`: off = null, never on by
  an update). A message counts only from the person paired, by id, in a place
  the channel uses (in a private channel, only in a thread of the bot's, unless
  it is an agent's own: below), written since it was on and minutes ago at most;
  all else is silence, in the log too. It runs as a RESTRICTED ASK (Ask invariant (h)) whose agent is
  `channel:<id>` (`clearance::access_for_answers`): the channel's clearance,
  plus its own `sees` (only agents' reports at first), vault never. Who reads
  the place is asked before the question is read and before the answer goes;
  the channel and every read of the answer, replayed turns included, are asked
  again last (`http::answer_still_readable`); what was read in place is fetched
  again and its shown words held against the rules
  (`looks::in_place_still_open`): gone, or not told in time, is a no. It changes
  nothing and delegates nothing, but for what an agent's own place adds. Quoted, pasted, forwarded and previewed text is
  `Incoming::shared`: fenced and never the pre-search (`rlm::AskOpening`). So is
  any part of a message an adapter doesn't know to be typed (`slack.rs`
  `is_own`).
  AT MOST ONCE: `channel_ask_take` before anything else, by the message's own
  id. Its end is a message of its own (an edit notifies nobody), then the sign
  is removed: `channel_asks.state` is `sending` BEFORE the request and looked
  for before another, `said` once it is there. ONE RULE FOR EVERY FAULT
  (`Asked::again`): wait as long as told, try for `Limits::sending`, then leave
  the row open with a problem on the card. `left_over` ends what no task of
  this run is at (`Runtime::going`, never times): a word in the thread, no
  second run. A new path that can fail goes through both; never drop a fault or
  end a row whose sign may still say "Looking…". One at a time, a few
  waiting (`AT_ONCE`). A test's message is a row in state `ours`, so a reply to
  it counts. `channel_asks` is the host's alone, never synced: a node
  that takes over starts with an `ask_since` of its own. One receiver, the host's, opened and closed by
  `ask::settle`, never beside a pairing's. Spend is `ask:<channel id>`. The
  words are only in `ask_log`, for `KEEP_DAYS` (`channel_asks_forget`); no log,
  mutation or error holds them.
- AN AGENT'S OWN PLACE (v91; `channels/ask/persona.rs`) is one that a single
  agent has, of those Hearthloom runs (`MessagingChannel::agent_at`): never the
  direct messages or the place all write to. While answering is on, EVERY message
  of the owner's there is for that agent, in a thread or not. Whose place it is
  stays with the row (`channel_asks.agent`) and is asked again in each
  transaction and before each step. `why_not_it` is THE ONE reason an agent isn't
  who answers there, and `answers.cant` the one why no question in the channel is
  answered: the page and the shell repeat them, never work them out.
  IT IS STILL THE RESTRICTED ASK, told who it is (`rlm::Persona`, built by
  `memory::as_itself`); the agent doesn't run for it and may live on another node.
  Without a persona the prompt stays byte for byte as it was. It reads what the
  channel AND the agent may (`clearance::answers_as`, from the synced governance
  row), and what it says it can see is worked out from both (`Live.within`, core
  `kinds_in_both`). THE ONE EXCEPTION (`looks::Answering`): its OWN jobs and messages go by
  the channel's limit alone. ANOTHER agent's go by both, through
  `KeyAccess::for_work_of` and `sees_work_of`: never test the kind `agents` by
  itself in a look.
  WHAT IT IS TOLD is the owner's own text, never the model's wording. "remember
  …", "keep", "forget" and "undo" need no model; else the model only says THAT a
  message tells it something. The whole message is kept at once; a part of it, or
  taking something back, is offered first. Nothing quoted, forwarded or previewed,
  and no mention. After "remember:" the words are kept whatever they are, a
  question too: Hearthloom tells the owner so. "undo" is about the newest of these
  things ALONE, an undoing too: in its thread or, written outside any, in that
  place within a day. Where that can't be undone it says so, and never reaches past
  it. `channel_ask_tells` does it and notes it on the row (`channel_asks.told`) in
  one transaction, so it is done once and can be told after a restart.
  WORK is a job of that agent's (`agents::propose_from_channel`): ALWAYS held for
  the OK in Hearthloom, whatever its rules let start; `never` still refuses.
  Whether work may still be asked for there is asked in the transaction that makes
  the job (`channel_ask_job`): what is behind it takes a while to read. Its messages
  go into that question's thread (`outbox_root`, by `agent_tasks.ask_id`).
  What was kept, taken back or made is said by Hearthloom (`Own`), under the
  answer: the model's word for it counts for nothing.
- `HEARTHLOOM_SLACK_API_URL` (tests) is taken only for `http://127.0.0.1:`.
  The tokens have one loader (`tokens_of`, under the lock of `Runtime::tokens`).
  Tests use `fake_slack.rs`; `tests/channels/run.mjs` runs the whole of it
  against `examples/fake-slack.rs`. No test talks to Slack.

## Materialized vs virtualized sources (architectural direction)

All 10 current adapters **materialize** (clone data into the episode log —
the substrate; law #1 applies fully). **Virtualized** sources (SHIPPED:
HearthFS mounts, and `mbox` mail archives via sidecar index — the Gmail
Takeout long tail; PLANNED: federated/live APIs, other brains)
stay at origin and are queried at need — surfaced through the source
registry, exposed as read-only RLM handles (vsearch/vfetch), and
**promoted** (materialized *on demand* via an explicit write, provenance
recording origin + fetch time, untrusted origins quarantine-first) when
worth keeping. The RLM query loop stays read-only; promotion is the
separate deliberate step. Virtual sources are best-effort/online; the
substrate never depends on them (an offline mount degrades to a clear
error). Big archives can serve BOTH tiers: a Gmail Takeout can be
Tier-1-materialized for its Core strata (Sent/Personal/Starred, filtered
ingest) and Tier-2-virtualized for the whole archive (a `gmail-archive`
source over `~/.hearthloom/archives/`). **The live watch (0.5.81,
`gmail_watch.rs`)**: one IMAP IDLE session on All Mail per MAILBOX
connected on the node (several since 0.5.98 — see SEVERAL MAILBOXES),
re-issued every minute (so settings, a disconnect or a fence are noticed
within one), runs `gmail_pull::pull_once(state, mailbox)` on any change
and at the catch-up interval (`gmail.watch` on|off, `gmail.watch.every_minutes`
1–60, node-local; `.<id>` suffixed for an added mailbox). `pull_once` is
THE one pull path of a mailbox and each mailbox's pulls are serialized by
its own lock (`gmail_pull::pull_lock`; `pull_all` skips a mailbox whose
watch is mid-pull) — never add a second puller of a mailbox with its own
cursor, and never a node-wide lock (one stalled mailbox would hold every
other one and the consolidation cycle). Every Gmail connection opens
through `gmail_imap::open_gmail`: the address lookup (`RESOLVE_TIMEOUT`,
on a thread of its own — the system resolver has no deadline; past
`MAX_STALLED_LOOKUPS` stuck ones a connect fails at once), connect, TLS
handshake and every read and write have a deadline (`CONNECT_TIMEOUT`,
`IO_TIMEOUT`; the `Bounded` stream keeps one after IDLE clears it) —
never `imap::ClientBuilder`, which sets none. A refused sign-in STOPS that mailbox — its watch, pull,
search session and drafts all check `mailboxes::refused` — until it's
saved again (`recheck_mailbox(id, true)`): retrying a bad Gmail password
risks Google locking the account. "Refused" is a TYPE
(`gmail_imap::SignInRefused`, made only from a `NO` reply to LOGIN — every
one but one that says it passes with time: an RFC 5530 `[UNAVAILABLE]`,
`[INUSE]`, `[LIMIT]` or `[SERVERBUG]`, or Gmail's connection or bandwidth
limits, `refuses_credentials`; never a list of refusal phrases, which
Gmail words many ways), never words in an error message: a dropped
connection or `[UNAVAILABLE]` at sign-in is an ordinary retry. A pull
also re-reads the labels of mail it already holds (`gmail_pull::relabel`,
≤ every 10 min: the newest ≤500 of the last 30 days, plus the archive's
next 500 records by index row, `gmail_relabel_row`, wrapping — so every
pulled message is read again in time). A record's UID counts only while
Gmail still has that Message-ID under it (`gmail_imap::current_labels`):
after a UIDVALIDITY change the old numbers name other messages, so a
message its UID doesn't find is looked up by Message-ID — searched by the
id its angle brackets hold (`searchable_id`: a key with a comment beside
the id, or folded, is no search term) and matched back by the import's
key. The `Category Personal` search asks for exactly the UIDs read (a
stretch's first and last UID can be a mailbox apart). A batch Gmail
refuses or answers unreadably is read again one message at a time and
only that message is left out (`per_item`); a connection failure still
fails the re-read. Mail that now
passes the Core strata becomes a memory (drafted from its archived copy);
the labels then land in the index (`mbox_index::set_labels`, kept in its
`label_updates` table, which a rebuild carries and indexes under — the
archive keeps the labels as received) in the SAME transaction as the list
of messages still to observe (`gmail_observe_pending` meta); then mail
that GAINED a label goes through `mail_triage::seen`/`observe` like new
mail, so a thread forms and the embers' watches see it, and leaves the
list only once recorded — a pull stopped in between, or an observation
that failed (arrival's too, the first sort's), is finished by the next
pull, which observes the list from the index before it connects (it
waits neither on Gmail answering nor on the new mail). Never
record labels without that list: a recorded label is never looked at
again. `mbox_index::meta_get` and `labels_of` return None only for a
missing key or message — an index they can't read (busy, locked) is an
error, and an error keeps the list and the message on it; never read it
as an empty list or a message gone. So is every other read of the index's
meta: the pull's cursor (`read_cursor` — read as none, the pull would
append its whole backfill window again), the stretch's position
(`sweep_position`), when labels were last re-read (`relabel_due`: an
error means not now) and `ids_current` (an error, never a rebuild). The
first sort of a mailbox's mail (`mail_triage::backfill`) reads archived
messages as bytes (`fetch_bytes`, never the lossy `fetch`: a rule's word
in a legacy charset must match), and what it couldn't read or record
goes on that list (`gmail_pull::keep_pending`, which takes the
mailbox's pull lock — the pull rewrites the list). Index ids are the import's key (`mbox::message_id_ref`, folded
headers included — `mbox_index::scan_headers`); a live archive indexed
before that (no `ids` meta, `ids_current`) is rebuilt once by its pull.
A rebuild holds the index's writer lock (`mbox_index::writer`) for its
whole run, and so do `set_labels`, `meta_set` and `append_index` — a
write that raced a rebuild was lost when the rebuilt file took its place.
A rebuild that can't read the old index's meta rows and label updates
(busy, locked, out of reach) fails and leaves it in place
(`mbox_index::carry_over`, one read transaction): the meta rows hold the
list. Only a file that is no database at all, or damaged, is rebuilt
over, without what can't be read: damaged meta rows take the label
updates with them (the labels are read from Gmail again), damaged label
updates go alone (the meta rows read — cursor, list — are kept). Never
make the carry best-effort again.
A message's privacy is read again in `observe` (`private_now`): the pull
makes its memory after reading it, and the memory can arrive private
(the sender's identity is). A message observed again keeps the thread it
joined — that thread's privacy and class decide what the watches see
(`observe`, `Store::mail_thread_of_message`). One that joins a thread
only later (it gained a label) and was written before the thread's
latest counts, but leaves that latest message — what triage reads — its
text and the thread's state as they are (`mail.rs::written_before`; a
latest dated after now isn't believed — the Date header is the sender's,
and a future one would keep every later message from the thread). Found private now, it
makes that thread private (`Store::mail_observe`, journaled; nothing
there makes a thread un-private), so triage never takes it. The label
re-read makes the threads of the memories it just made private at once,
from the record alone (`mail_triage::close_private_threads`, before it
reads the index again — a sorted thread is never looked at by triage
again). A memory that turns private some other way (a copy from another
node, the owner's label) leaves the thread as it was, so triage also
looks up the memories of each thread's messages right before a model
reads it, by the keys the thread index kept (`memory_refs`, v70;
`mail_triage::for_model`; an error fails the round): a thread with a
private one is made private (`Store::mail_thread_make_private`) and left
out. A message recorded before v70 (keys NULL) has them read again from
the live archive that holds it under its id (`keys_from_archive`,
`mbox_index::head_of`) and kept; so does a thread's latest message this
node's index doesn't hold (another node recorded it — threads mirror, the
index doesn't). One no live archive holds under that id (the import keyed
it otherwise — a second Message-ID header — this node hasn't pulled it,
or the archive is gone) can't be checked, so its thread WAITS — never
sent on its id alone, its label left as it is (a node that took over
another's mailbox holds none of its archive, and a private label is for
good and syncs back); triage pages past waiting threads
(`Store::mail_threads_to_triage_from`, a page at a time on the blocking
pool with a pause between pages) so they never hold up the rest,
and passes over one it found waiting without reading the archives again
(`mail_triage::waits_still`, in memory) until the thread changes, the set
of live archives here changes, or `WAIT_RECHECK` (10 min) passes — a
backlog of waiting threads is looked up once, not by every round. And
whatever reads a
thread's message later (class-waiting watches, drafts) takes its labels
from the index (`mailboxes::labels_now`), never the archived header. A
memory keeps the labels it was made under (episodes are append-only; mail
refs can't be revisioned). It pauses while the node is fenced and publishes
`roles.mail` (any mailbox watched) and `roles.mailboxes` in the node list.
**Gmail live federation (Tier 3)
SHIPPED 2026-08-10** (design log entry same date): the `gmail_pull`
automation (cycle cadence, `gmail_pull::pull_all`; a silent no-op until a
mailbox is connected) pulls new mail over
app-password IMAP (`imap 3.0.0-alpha` DELIBERATELY — the first line
whose imap-proto parses X-GM-LABELS; don't "upgrade" it back to 2.4)
into each mailbox's rolling live archive (`archives/gmail-live.mbox`
for the first, `gmail-live-<id>.mbox` for an added one) + incrementally-appended
sidecar (`mbox_index::append_index` — NEVER append to the Takeout mbox:
its fingerprint invalidates and a full rebuild follows), annotates
categories via an X-GM-RAW search over the UIDs pulled (X-GM-LABELS does NOT carry
them), materializes Core strata as `source="mbox"` + Message-ID so the
archive overlap dedupes via UNIQUE(source,source_ref), and advances its
`uidvalidity:last_uid` cursor (sidecar meta, rebuild-surviving) only
after everything else succeeded — replays are idempotent. First run
backfills `GMAIL_IMAP_BACKFILL_DAYS` (default 90), caps 2000/run, and
registers the `gmail-live` virtual source. See
`virtual_source.rs`, `mbox_index.rs`, `gmail_pull.rs` and `gmail_imap.rs`.

## Peering vs federation (two surfaces, DIFFERENT trust models — never unify)

Two nodes talk in two fundamentally different regimes; keep them separate
protocols with separate endpoints (peering = `/v1/sync/*` peer-scope;
federation = `/brain` + network-hello + RLM vsearch, friend-scope). See
the design log 2026-07-14.

- **Peering = ONE owner, two co-deployed nodes, FULL trust** (private
  replicates both ways, vault-locked on both). Version skew is only the
  transient dual-deploy window. So peering stays DUMB: no capability
  negotiation, no willingness. It needs only the wire-compat discipline
  below to survive the window. Do NOT add manifest machinery to peering
  (Phase 5 key-sync already works this way — feature-detect + degrade).
- **Federation = MANY owners, independent deploys, BOUNDED trust.** Mixed
  versions are PERMANENT and a peer may be old/forked/lying. This is where
  versioning + manifests live (deferred until federation is actually built).
- **The CAN / MAY / WILL-ENFORCE model** (federation): **CAN** = capability
  (the op exists; impersonal, version-tied, cacheable). **MAY** = willingness
  = the per-requester OFFER computed from the sender's local scoping ∩ the
  grants given to THAT key (directional/asymmetric, dynamic — NO version
  bump, short TTL, invalidate on grant change). **WILL-ENFORCE** = the vault
  + `Store::scope_guard` at read time. The offer is an advertised CEILING and
  a courtesy, NEVER the enforcement — the guard filters every read regardless
  of what was advertised (same rule as "capabilities are claims"). Express an
  offer as a scope descriptor, never a data enumeration.
- **Gate behavior on a `protocol` integer + capability strings, NEVER on the
  semver release string** (a forked build carries any version). Version
  capabilities when a wire format breaks (`search-v1`→`search-v2`). Keep the
  wire EXCHANGE schema (EpisodeDraft, manifest JSON) decoupled from the
  internal `PRAGMA user_version`.
- **Wire-compat discipline (BOTH surfaces, every peer/federation message):**
  additive fields only — never remove, rename, or repurpose a field within a
  protocol; ignore unknown fields (serde default); feature-detect-and-degrade
  per-op (404/405 → skip that op, never fail the whole exchange).

## Invariants to preserve when changing code

- **PROVENANCE IS RECORDED ON ARRIVAL, NEVER REWRITTEN (v61, 0.5.78 —
  design log 2026-11-03).** `apply_batch_from` records every newly landed
  episode's origin in the same transaction (`store/provenance.rs::
  record_arrival`, INSERT OR IGNORE: first arrival wins). A synced
  episode's origin travels BESIDE it (pull page `origins`, push body
  `origins`, keyed by source + source_ref) — never inside EpisodeDraft,
  and only a `peer` key's are believed (`http.rs::ingest` clears the rest:
  anyone else would be choosing an episode's provenance). A new path that
  inserts episodes without `apply_batch*` skips provenance; a new sync
  path that applies a peer's episodes must pass its `origins`. Trust is
  decided at the same door: `trust_for` turns a `self` claim from a
  source others write (`OTHERS_WORDS_SOURCES`) into `imported` — add a
  new such importer's source there, never trust its `self`. Owner-only
  views: the provenance names nodes and agents (`/v1/episode/{id}`'s
  owner branch, the CLI, Ask's `read_episode` line).
- **THIS SOURCE IS MINE IS READ AT CHECK TIME, NEVER STORED (v68, core
  `store/owned.rs`).** The owner's list (`owned_sources`) names parts of
  sources in `OTHERS_WORDS_SOURCES` whose text is the owner's: a git
  repository by its remote address (`git_repo_key`: host/path,
  lowercased, no user name, no `.git`; a repo with no remote can't be
  named), counting only commits whose author address (the body's
  `author:` line, checked against the `commit`/`repo` lines and the ref —
  `git_author`) is one of the owner's (`owner_emails`: every connected
  mailbox on any node and its aliases from the synced node list, plus
  the profile card's addresses — NEVER the owner Person's attributes,
  which any commit naming the owner fills) and that carries no one
  else's words (`git_commit_concern`: its record carries the adapter's
  `committed:` and `parents:` head lines (`git_commit_head`) — a commit
  an earlier version imported has neither, can't show whether it is a
  merge or when it was made, and stays outside text (re-importing
  doesn't replace it), and so does one at a shallow clone's cut-off,
  where git shows no parents whatever it had (the adapter reads the
  clone's `shallow` file and writes `parents: not fetched`,
  `GIT_PARENTS_NOT_FETCHED` — never an empty list, which reads as a first
  commit); not a merge — more than one parent, or a default
  merge subject — no `Co-authored-by:` trailer naming another address
  (Claude Code adds one), text read whole up to `COMMIT_TEXT_CHARS`) and
  with no run of one of the owner's agent tasks anywhere from its author
  date to its commit time (`agent_tasks` started_at → finished_at; an
  unfinished one — its agent deleted mid-run, its node gone — runs until
  `LONGEST_AGENT_RUN_SECS` past its latest stamp, the longest agent
  timeout plus the runner's grace, only when the run started on Claude
  Code or is a standing order's procedure (`agent_tasks.harness`, kept as
  the run starts — `start_agent_task`, the one way the runner starts a
  run, which keeps it as `start_agent_task_run` does; `procedure` for a
  procedure the daemon runs — never the agent's setting now, which the
  owner can change while a job is still out), which the daemon kills at
  its time limit; a Hermes or
  OpenClaw run, a task started again on another harness, or one started
  before harnesses were kept (none recorded), runs on until it is
  closed — Hearthloom doesn't stop those; an amend, rebase or cherry-pick keeps the author date
  and sets the commit time, and the next one sets it again, so an agent's
  rewrite in between leaves no time of its own — never go back to
  checking the two times alone). Git doesn't check an author address, or either date —
  anyone whose commit reaches a marked repository can write the owner's
  — and the UI says so; never describe it as "commits by anyone else
  stay outside". A substack publication by its host, every post counting
  (guest posts too); the adapter keeps a post only under the host that
  served the archive, after redirects, fetches its text there (a
  `canonical_url` naming another host is left out) and writes that host
  as the post's FIRST line (`served from: …`, `substack_served_from`) —
  a post without it (an earlier version's, which filed posts under
  whatever address the server's JSON gave) or naming another host stays
  outside text.
  `first_untrusted_episode` and `entity_names_unverified` (so
  Ask's outbound gate, traverse names, and the agents' taint rule) judge
  each candidate through `OwnedWords::covers`; stored trust never moves.
  Both look at everything outside the listed sources in one cheap
  `LIMIT 1` query first and read only the listed sources' candidates
  whole; `OwnedWords` reads the owner's addresses only when a candidate
  gets that far, once per check, and the agents' runs only for such a
  commit: the ones never closed once per check, and two looks for a
  finished run that ended after its author date and started before its
  commit time — one of a day or less among the runs that finished from
  its author date to a day and five minutes past its commit time
  (`RUN_FINISHED_DURING`, by `idx_agent_tasks_finished`), and a longer
  one among the runs that may have lasted more than a day, a length at a
  time (`long_run_between`: `LONG_RUN_DURING` once for each count of
  digits in a run's whole days, 1 to 6 — a run under 10^d days going at
  the commit time finished within 10^d days of it, so only the runs of
  that length that finished then are read — and `ODD_RUN_DURING` for runs
  whose times can't be read or lie a million days apart, none a clock
  wrote; all by the partial expression index
  `idx_agent_tasks_span`, whose expression and condition the queries
  repeat word for word) — never the task history before or after it,
  however long it grows (a bound on one end only let an old commit read
  every run since, long ones too). They run on every Ask tool result
  and agent record read — keep them off the common path.
  The idle refresh leaves out a known checkout that overlaps one of this
  node's agents' working folders (`consolidate.rs::refresh_git_repos`),
  as it does those agents' Claude Code sessions.
  It fails closed: a writer other than the source's own importer
  (`adapter:<source>` — only the owner may name an adapter, on
  `/v1/ingest` AND the virtual-source register/promote routes an
  ember's `ingest` key reaches; a peer's origin is believed only from a
  peer key), an unknown writer, a trust other than `self`/`imported`, an
  unreadable ref or author line, an unknown author or commit time, a
  record without its parents or serving host, or no known owner address
  all stay outside text. A new source joins only by
  defining its key (and an author reader when items can have different
  authors) in `OWNABLE_SOURCES`; one whose items mix authors or carry
  fetched content goes in `NOT_OWNABLE` with its reason. Adding needs
  `require_owner` AND an open vault (it relaxes the gate); removing needs
  the owner. The owner's addresses are part of the gate: while a
  repository is listed, adding one (profile card, a mailbox's aliases,
  connecting a mailbox — its address and the aliases kept for it, which
  a reconnect brings back; checked before the sign-in is tried and again
  after it) needs the owner and an open vault too
  (`http.rs::may_add_owner_addresses`; only what reads as an address,
  `owned::owner_address`, as the addresses are read — a card line that
  doesn't can never be the owner's, so it is never "new"), and every address change — a
  disconnect too — is journaled into the list's history
  (`owned_addresses_changed`, op `addresses`). These changes take turns
  (`http.rs::owner_addresses_turn`, an async lock — a waiting change
  yields its runtime thread — held from the last check until the
  change is saved, published and journaled, that work running on the
  blocking pool, `in_turn`, so a slow Keychain save holds no runtime
  thread — the turn goes into that work and ends with it, so a request
  that ends early (its client gone) never lets another change in
  before its save is done; never held while waiting on
  something outside the node, such as Gmail's answer to a sign-in): a
  new route that changes the owner's addresses takes the turn too, or an
  address taken off between a check and its save comes back. Stamps
  have whole seconds and a tombstone at or after a row's stamp removes
  it on every node, so a re-add is stamped after the entry's last
  tombstone and a removal's tombstone never before the row's stamp
  (`journal_op_at`). The list shows how many
  stored memories each entry names (`owned_source_stored`, as the viewer
  sees the record — private ones only with their vault open; the count
  steps through the source a repository or publication at a time on the
  `(source, source_ref)` index and reads only the parts an entry's key
  may be in, `owned::ref_part` — a key holding a `#` only the parts whose
  key begins it and the few with no key that can hold one, never a local
  checkout's —, one look per other part — never every
  memory of the source; `owned_entry_stored`, and adding one counts only it), so an entry
  that names none is visible. No MCP tool, ember route (it's off the ember
  read list) or scoped key reaches it (`test_no_key_but_the_owners_
  reaches_the_list` runs requests through the router). A new taint check
  must go through `OwnedWords` too, or it disagrees with Ask about whose
  words a commit is.
- **RETIREMENT IS SUPERSESSION BY NOTHING (v59, D.12 — design log
  2026-10-17).** A retired episode is marked `superseded_by =
  'retired:<retirement id>'` (core `store/retire.rs`), so EVERY reader that
  honours supersession honours retirement. The rule a new query must keep:
  a SQL statement that reads episodes or what hangs off them
  (episode_entities, edge_provenance, chunks, episode_fts, intent_matches,
  semantic_pairs, opportunities) carries `superseded_by IS NULL` (or the
  NOT IN form over the partial index: `episode_id NOT IN (SELECT id FROM
  episodes WHERE superseded_by IS NOT NULL)`), or says why it must see
  every episode with `/* all-episodes: <why> */` in the statement (a `//
  all-episodes:` line just above, for prompt text). Sync exports, export,
  existence/dedupe checks, privacy relabels and the Memories forensic view
  are the legitimate all-episodes readers. `test_every_reader_honours_
  supersession` scans core + daemon sources and FAILS THE BUILD otherwise.
  What a retirement switches off is DELETED WITH ITS PRIOR STATE SAVED in
  `retirement_rows` (links, edge provenance — an edge left with none gets
  `t_expired` —, intent matches, opportunities, map points, semantic
  pairs) or updated likewise (`entities.hidden_by`, beliefs back to
  `proposed` + journaled, `sources.retired_by`); the undo replays that
  record newest-first and conditionally (a memory superseded since, a
  belief decided since, stay as they are). The EVENT syncs
  (/v1/sync/retirements, LWW); the undo record never does — entity and
  edge ids differ per node, so each node applies the event itself
  (`retirement_apply` / `retirement_undo_local`, caught up every cycle by
  daemon `retire::catch_up`). New episodes a live retirement covers land
  retired inside the ingest transaction (`ArrivalRules`: a retired
  source, a late retired memory or ticked summary, a cascade of a retired
  seed, a `#r<n>` revision of a retired memory). Ticked summaries are
  REWRITTEN, never patched, under `<replaced ref>@<retirement id>` by
  `consolidate.rs::rewrite_summaries` on the thinking node; a rewrite
  that comes out empty is marked done (`rewrite.skip.<ref>`) so it never
  loops. Summaries record what they read (`record_summary_inputs`) —
  a new summary pass must too. `latest_summary` is the live digest;
  `latest_digest_written` (retired included) answers "is today's done?".
  Retiring needs the owner; a whole source needs the vault open; a
  private memory only retires while it is visible. `apply_extraction`
  links nothing for a superseded episode (a peer's verdict must not
  bring retired links back); a new live link un-hides an entity.
- **OPERATIONAL DURABILITY (v43, the 2026-07-27 task-loss fix).** Operational
  tables (tasks, notes, intents/goals, self_model, privacy_rules) are PRIMARY
  mutable state — NOT rebuildable from the episode log. Every create/change/
  delete MUST append a full-content post-image to `op_journal` via
  `store::journal_row`/`journal_op` (hard-deletes journal a `delete` tombstone
  BEFORE removing the row; notes also splice the markdown body under
  `__body__`). A new operational write path that skips this makes its content
  UNRECOVERABLE — that is the exact defect that lost a checklist. `restore_*`
  methods rebuild from the journal (`/v1/tasks/{id}/restore`,
  `/v1/tasks/deleted`). op_journal is Exported in TABLE_CLASSES.
- **A HUB LEAVES OUT ONLY WHAT THE ASKING PEER SENT (0.5.74).** Every
  export a peer pulls takes the asker's key name and skips `actor =
  'peer:<asker>'` (`sync_export_for`, `journal_export_for`); the blanket
  `actor NOT LIKE 'peer:%'` is only for a spoke pushing to its hub. Until
  0.5.74 the episode export used the blanket rule on the hub too, so a
  second spoke never received the first one's episodes (the comment said
  "v1 is exactly two nodes"). A new pulled leg follows the same rule.
- **SYNC LEGS PAGE BY A LOCAL STAMP OR SEQUENCE, NEVER BY THE SENDER'S
  (v57, multi-node M4).** A row relayed through a hub keeps its original
  stamp; a third node's cursor is past it, so a leg that pages by
  `updated_at`/`ts` silently never forwards it. Timestamp legs page by
  `synced_at` (millisecond UTC, set by triggers on every local write AND
  every peer apply — `store/mod.rs::RELAY_STAMPED` + `relay_stamp_sql`;
  the cursor is `page_cursor`); episodes' scope leg by `scope_synced_at`;
  rowid/seq legs (episodes, photos, journal) were already safe. A new
  timestamp leg: add its table to RELAY_STAMPED in a migration and page by
  synced_at. Last-writer-wins decisions still use the TRUE stamps. Every
  leg's cursors go in `store::PEER_CURSOR_KEYS` (unpairing and a new pairing forget exactly those; a test checks sync.rs).
- **PEER-SYNC IS THE DEFAULT FOR EVERY NEW SYSTEM (Jon 2026-08-16,
  recorded as law).** Any new table/subsystem holding user-visible state
  gets a peering leg unless a specific exclusion is decided and written
  down (in code comments + design log, like the export TABLE_CLASSES
  discipline). The telemetry-leg pattern (append-only, id-keyed
  INSERT OR IGNORE, ts watermark, feature-detect-degrade) is the
  cheapest template; llm_usage (v50) is the worked example. Node-local
  by design remains legitimate ONLY with a stated reason (e.g. friend
  KEYS, api_keys/sessions — secrets never sync).
- **Notifications from idle passes use a stable `dedupe_key`**
  (`consolidate.rs::notify_written`: `weekly-review:<week>`,
  `chapter:<YYYY-MM>`; budget.rs: `llm-budget:<month>:<level>`). Both
  of a user's nodes run the same passes; the notification exchange merges
  rows by (origin, dedupe_key), so a random or time-based key would ping
  twice. Announce only what is NEW to the user (the chapter pass
  announces only the month that just ended, never the backfill).
- **Every LLM call goes through daemon `llm::call`** (llm.rs) — it
  times the call and lands the v50 llm_usage ledger row (success AND
  error). A direct `provider.complete()` call site silently escapes
  token accounting — the exact defect v50 fixed; don't reintroduce one.
- **ASK INVARIANTS (2026-10-05, design log same date).**
  (a) The Ask system prompt must stay BYTE-STABLE within an ask — it is
  sent as a cached block; a date, counter or per-question string in it
  silently zeroes the cache (volatile text goes in the conversation;
  check `cache_read_tokens`). (b) THE OUTBOUND GATE (`rlm.rs::Flow`):
  any handle that sends a model-chosen string to another person's node
  must be in `FRIEND_TOOLS` — it then runs only when the user's own
  words name that friend and before the ask has read non-`trust='self'`
  content. Never move that check into the prompt. (c) No recursion past
  depth 1: `map` sub-calls get no tools. (d) Rows that fan out to a
  model in bulk go through `Store::read_query_public` (private excluded
  even with the vault open), never `read_query`. (e) Tool results enter
  the conversation inside `<tool_result>` fences. (f) STREAMED ANSWER
  TEXT IS A PREVIEW (`delta` events from `rlm.rs::AnswerStream`, only
  on /v1/query/stream): the `answer` event stays the one authoritative
  text — citation check, ask_log, what the panel keeps. Any path where a
  streamed reply does not become the answer must send `answer_reset`
  (`retract()` in `run_query`); a new provider's `complete_streaming`
  must return the same `Completion`, usage included, as `complete` — or
  not override it (why `custom` endpoints are not streamed).
  (g) ASK AS COORDINATOR (daemon `agents/coordinator.rs`): THE ROSTER
  HANDLES, READS ONLY — and `recipes {query?}` (0.5.102: the owner's
  recipes and the ember recipes they adopted; its first line carries
  `OWNERS_WORDS_ONLY` only when no publisher's recipe is shown, and an
  ember recipe shown is a `PACKAGE_WORDS` label in `transcript_reads`; its
  publisher's title, summary, labels and options are written `quoted`; Ask
  suggests one only as a `recipe` action fence, which the owner fills in,
  drafts and makes through the recipe routes — Ask never starts it — and a
  run made from it names the ask (`RunIn::from_ask`): an ask that had read
  outside text taints the task, since its fields can carry that text) — `agents {query?, state?, after?}` (find), `agent
  {name, section?, from?}` (describe), `board {name?, before?, entry?,
  from?}` (read) — in the
  RLM's handle set, never MCP tools; a later kind of agent (Claude Code sessions) joins
  `all_agents` and shows through them unchanged. Only the OWNER'S asks
  reach them: `run_query` refuses them for an asker the server didn't name
  as a person (`agent:key:…`), and `coordinator::run` for a request whose
  read scope isn't the owner's (`store::not_the_owners_request`, the mark
  that hides boards) — never another key's view. They show what the
  roster shows the asker, under its vault: a report or task of a
  vault-open ask, a private board, how an agent is set up (charter,
  clearance dial — never its compartments' contents — boards) only with
  the asker's vault open; the role and strengths of an agent Ask may use
  always (its prompt has them); a board entry an agent wrote whose labels,
  read again, hold anything of the vault is withheld while locked
  (`supervision::shown_while_locked`); a failing order's run error (the
  run's words) never. "ASK MAY USE" IS ONE RULE: `agents::ask_may_not_use`
  (stopped, the charter's switch off, switched off) decides `propose_with`,
  `agents_prompt_section` and what the handles say — a stopped agent is
  described as stopped and never offered. WHAT ISN'T THE OWNER'S WORDS
  TAINTS: a report is shown only with its memory id beside its title (so
  `Flow` finds it untrusted like any memory), and a `board` result's first
  line ends with `OWNERS_WORDS_ONLY` only when every entry it shows is the
  owner's — anything else taints (fail closed), and an agent's entry is
  written on one line, quoted and escaped (`quoted`: its section's name and
  a proposal's target too — none can close its quote). A `board` page is BUDGETED BEFORE IT IS
  WRITTEN to what Ask is shown of a result (`RESULT_BYTES` =
  `rlm::PREVIEW_CHARS`): the newest entries first, each cut with the way
  to read it whole, and the cursor to earlier ones (from the oldest shown)
  always kept — the preview cut used to drop the newest entries and the
  cursor; a long entry or the board's own text is read whole a stretch at
  a time (`entry`, `from`), under the page's rules. `agents` and `agent`
  are budgeted the same way (`Fill`): whole items while they fit, then the
  call for the rest (`after`; `section` + `from`) — never cut by the
  preview; a line longer than `LINE_BYTES` goes on over the items after it
  in `agent` (`split_line`), and in `agents` ends with the `agent` call
  that shows it whole. A page's entries have their labels read again at once
  (`shown_while_locked` over the page, never per entry), and what waits
  for the owner is counted before any limit (`pending_approval_counts`).
  A hand-off naming an agent Ask may not use — switched off too — is
  refused, never given to another. For briefs, `transcript_reads` labels a
  board read by its note id (`BOARD_WORDS`: only an agent cleared for the
  board takes it) and by the carried labels of every agent entry whose text
  it SHOWED (`coordinator::shown_entry_ids` — a refused or withheld one
  carries nothing; read again, `labels_read_again`; one trimmed or gone
  since is `unlabeled`; never the owner's `OWNER_WORDS` labels, which
  dispatch would rebuild as the owner's turns). THE PLAN FENCE: an `action`
  fence of type `plan` (`{title, board, steps: [{agent, do, reports}]}`)
  the dashboard renders as a form (`app.js` `openPlanForm`; its text and
  post in `plan.js`, run in Node by `tests/plan/post.mjs`): the owner
  picks or makes a board, reads and edits the text — built from the
  spec's fields one line each, unseen characters dropped — and only "post
  as my entry" writes it, through the owner's own board routes (`POST
  /v1/boards`, `/v1/boards/{name}/entries`), as the owner's entry. A new
  board is made ONCE (`postPlan`): the length is checked before anything
  is written, and the board made is picked at once, so a failed entry
  write is tried again on it, never by making it again; a form cancelled
  while a request is out updates nothing, and its post still lands. Only an active
  board is offered, and a new board never takes a name a board holds
  already, an archived one too (`planBoardChoice`; a vaulted board isn't
  listed while the vault is locked, so its name can be offered then, and
  the server refuses it as a duplicate). The notes beside the
  agents a plan names FAIL CLOSED: a board whose readers can't be read
  never says an agent can read it (`agentNotes`), and only the latest
  check for the board picked now, while the form is still there, writes
  them (`agentChecker`). Ask
  never writes on a board or messages an agent; the plan's progress is the
  agents' own entries.
  (h) A RESTRICTED ASK (`rlm.rs::AskReach::Restricted`) for every request
  that reads under a compartment filter or by an agent's key, or comes from a messaging channel — decided
  from the `KeyAccess` the middleware resolved
  (`clearance::reads_restricted`, `http::run_ask`), never from the
  request; a `Full` ask under a filter is refused (`run_query_with`). It
  keeps ONLY `RESTRICTED_HANDLES` (search, recall, traverse,
  read_episode — each reading through `episode_guard`/`scope_guard`/
  `scope_hider` only, in the request's read scope via
  `scoped::spawn_blocking`; search without its live-notes leg,
  read_episode without the provenance line) and, for an AGENT'S key, the
  LOOKS its switches turn on (`agents/looks.rs`: notes, tasks, agents, jobs,
  origin, usage — see WHAT AN AGENT CAN SEE); any other handle is refused
  before it runs and recorded as a `refused` step, never as a read.
  `rlm::HANDLE_KINDS` decides every handle (`not_for`; a test fails on one
  `run_tool` runs and nobody decided). Its system prompt is the fixed
  `RESTRICTED_SYSTEM_PROMPT` plus what the one table says it can and can't
  see (`restricted_prompt`, byte-stable while the switches stay) — nothing
  of the record (no BRAIN.md, inventory, virtual or network section). When
  the answer needed a kind that is off — the model names it in `needed`,
  checked against what is really off, or tried its handle — Hearthloom adds
  its own line saying so and where to turn it on (`say_what_is_off`), and
  the card shows it was asked for.
  Every result is checked again under the access
  (`clearance::refused_reads`, MCP's backstop, per item: what fails is
  dropped and logged) and so is every citation (`readable_citations`). It
  never delegates. The asker is the server's: `agent:<id>` for an agent's
  key, `agent:key:<name>#<key id>` otherwise (`asker_of` — BY ITS ID: two
  keys can share a name); it continues only a
  conversation EVERY turn of which it asked (`ask_thread_askers`, past
  the vault guard), and an earlier turn that read what it may no longer
  read replays without its answer (`turn_still_readable`) — AND SO DOES
  EVERY TURN AFTER IT, which could repeat it (`http::replayable_turns`,
  over the whole conversation as recorded, never the turns the request
  names). What a turn read is what each of its lookups RECORDED it
  returned, by id (`rlm::Shown`, the step's `shown`: graph entities too,
  and what a clipped trace cut; a look records its kind and ids, looked up
  again by `looks::still_shown`) — never ids read back from the text; a
  lookup that ran without them can't be checked and withholds the turn,
  and an id the record no longer holds is refused. An agent's key
  that read outside text through Ask taints its running tasks
  (`agents::taint_from_ask`). It never delegates in an agent's own place either:
  there its reply can name a job or something to keep, which only
  `channels/ask/persona.rs` acts on (`rlm::extras_of`; MESSAGING CHANNELS). A new handle joins `RESTRICTED_HANDLES` only
  after every store read it makes is shown to go through the guards. MCP's
  `ask` tool (`mcp_ask.rs`, `{question, thread?}` → `{answer, citations:
  [{id, title}], thread}`) goes through the same `http::run_ask`, held to
  `rlm::AskLimits::mcp` (`MCP_ASK_SECONDS`, `MCP_ASK_ROUNDS`: clients drop
  a tool call after about a minute); listed only for a key whose grants
  include Ask, or the owner, on a node with an AI provider, and refused as
  unknown to anyone it isn't listed for (a node with no provider says so).
  Its daily cap is counted there (`/mcp` skips the middleware's).
- **AN ASK CONVERSATION IS PRIVATE AS A WHOLE (Jon 2026-10-06).** One
  turn asked with the vault open seals every turn of its thread:
  `ask_start` stamps `sensitive` across the thread, and EVERY ask_log
  read goes through `Store::ask_guard` (thread-aware — it also seals
  conversations recorded before the stamping) or the matching TEMP VIEW
  in `VAULT_SHADOW_VIEWS`. Never filter ask_log on `sensitive = 0`
  alone: that shows half of a private chat. `sensitive` carries WHY:
  1 = a vault-open turn (PERMANENT — never offer to unseal it), 2 =
  sealed by hand via `ask_set_private` (reversible, vault open only);
  test `!= 0`, never `= 1`. The history lists
  conversations (`ask_history` → one row per thread), and the panel must
  re-read on every lock change (`app.js::askVaultChanged`, fired from
  `paintVault`).
- **ASK MAY ACT — ONLY THROUGH agents/ (0.5.67; supersedes "Ask never
  acts", Jon 2026-10-17).** A `delegate` reply from the Ask model becomes
  an `agent_tasks` row via `agents::propose`, and EVERY action is decided
  by `store/agents.rs::decide` (auto / ask / never per action class;
  unknown classes and an empty list are `other`; THE TAINT RULE: after a
  task has read content the user didn't write, EVERY action asks, whatever
  its class, mode or preset — `never` still wins, and only the owner's
  `taint_guard` switch turns the rule off). A task's taint is NOT fixed
  when it is made (0.5.77): `tool_permission` taints it after any allowed
  tool `outside_content` names (WebFetch, WebSearch, a non-Hearthloom MCP
  tool, a web or friends tool, a network shell command), and an agent's
  key reading the record through `/mcp` taints its running tasks when the
  result holds someone else's words (`taint_from_record_read`, the same
  check as Ask's `untrusted_episodes` — via
  `Store::first_untrusted_episode`, never `read_query`, which refuses
  under an agent key's area filter and would fail closed on every read).
  A new tool that brings in outside content goes in `outside_content`.
  Dispatch to a harness Hearthloom can't see inside (depth partial or
  dispatch-only: Hermes, OpenClaw) is judged on the model's `needs` PLUS
  everything the harness can do (`dispatch_classes`); never on the claim
  alone — and once such a task RUNS it is tainted (`taint_if_unseen`,
  0.5.100: Hearthloom can't see what it reads), so every action Hermes
  routes back asks the owner.
  APPROVAL CARDS SHOW THE WHOLE INPUT (0.5.100): `agent_approvals.detail`
  keeps the full tool input up to `DETAIL_CHARS` (`fit_detail` clips the
  input, never the JSON — a cut used to lose the input AND the reason),
  and the API's `input_shown` / `brief` / `request` / `summary` reveal
  every unseen character (`unseen::reveal`, ⟦U+…⟧, counted in `hidden`).
  A stored `input_chars` marker means the input is incomplete: the page offers
  Decline only, and `Store::decide_approval` refuses approval under the same
  store lock as the decision. Never approve a clipped or raw representation. Per-tool governance
  (`agents/mod.rs::tool_permission`, the Hermes hook, `/mcp/governance`)
  goes through the same `decide`. Never add a path where Ask, an
  agent, or a harness acts without going through `decide`. Default policy
  is ask-for-everything. Ask's `action` fences (Desk prefill) are
  unchanged; a `plan` fence is one more of them — the owner's click posts
  it on a board as the owner's entry, Ask writes nothing (Ask invariant
  (g)). Agent CONFIG routes need owner + vault; approvals need owner
  only (vault too when the task is `sensitive`). Agent configs are
  node-local (secrets in .env.sealed as HEARTHLOOM_AGENT_<ID>_{KEY,TOKEN,
  HOOK}); policy/tasks/approvals sync (/v1/sync/agents, LWW; a write that
  changes a task's state stamps it forward, past its own stamp —
  `agents.rs::task_stamp_sql` — and a tool call's count or note never
  past the clock, `task_touch_sql`; never a bare `now_utc()`; AN ENDED
  TASK STAYS ENDED — `TASK_ENDED`: a peer's copy never takes one back to
  proposed/queued/running however new its stamp, and an open task takes
  a peer's end whatever its stamp, as a state change here — its result,
  error, end time and output labels, never blanking one held — keeping its
  own counts — `agents_sync_apply`; between two ends the newer wins). A NOTE
  on a running task goes through `note_running_agent_task`, never a status
  write, which would undo a stop made at that moment.
  Harness
  callbacks (`/mcp/governance`, `/v1/agents/tasks/{id}/report`,
  `/v1/agents/hook/{agent}`) bypass API-key auth in the middleware and
  check their OWN tokens (per-task in memory, or the sealed hook token).
  The Claude Code bridge MUST keep `--setting-sources project
  --strict-mcp-config --permission-prompt-tool …` so the owner's own
  Claude Code allow-rules can't skip governance. The Ask card arrives as
  a `task` SSE event BEFORE `answer` (the panel closes on `answer`).
- **AGENT CLEARANCE: LABELS ON CONTENT, A CLEARANCE PER AGENT, ONE FLOW
  CHECK (v74, core `store/clearance.rs` + `store/compartments.rs`, daemon
  `agents/clearance.rs`).** Each agent's clearance sits beside its policy
  override in `governance` (synced and journaled with it, but LWW by ITS
  OWN stamp, `governance.clearance_at` — `clearance::clearance_lww` on the
  agents leg; a policy edit's `updated_at` never moves a clearance, and a
  clearance change never touches `updated_at`, so neither can undo the
  other on a peer): `memory` =
  `all` (no compartment limit — what agents could read before) |
  `compartments` (a list: `area:<life area>`, `source:<name>`,
  `project:<Project NAME>` — names, because entity ids are minted per
  node and a clearance syncs and moves; each node resolves the name to its
  own entities, every Project of exactly that name and its merge group,
  and a name it doesn't hold admits nothing — admitted as a UNION; so
  only the owner renames a Project (`entity_rename` → `require_owner`
  for one, failing closed): a key that freed a cleared name and gave it
  to another Project would move the clearance; the agent's OWN reports —
  source `agent`, origin naming one of its tasks, `ContentLabel::
  report_of` — are in every compartment clearance it holds,
  `CompartmentFilter::with_own_reports`, both twins, never a nameable
  compartment and never alone: a clearance that admits nothing here still
  admits nothing; only reports of runs STARTED UNDER the clearance it
  holds now — each run records WHICH clearance when it starts, the stamp
  its MEMORY last changed under and a hash of that memory's VALUE
  (`clearance_identity`: its level and compartments as this build reads
  them, sorted, in canonical form — two texts of one value are one
  clearance, a text that isn't one names none; the TALK LIST AND BOARDS
  ARE NOT PART OF IT, so the owner changing either never makes running
  tasks count as started under another clearance — what a task read of a
  board travels as `BOARD_WORDS` instead; the memory stamp is `memory_at`
  inside the stored clearance's text, kept by `agent_clearance_set` while
  only talk/boards change, believed only when no later than
  `clearance_at`, else `clearance_at`; in
  `agent_tasks.clearance_at` / `ContentLabel::report_clearance_at`),
  admitted when equal to the one held now or stamped later; never by when
  the run started (a host that hadn't heard of a narrowing starts runs
  under the old clearance after it), nor by the stamp alone (two nodes
  can store different clearances under one second's stamp, and the tie
  replaces one without moving it) — so a report written under a wider
  clearance stays out once the owner narrows it) |
  `none` (no key at all;
  still orchestrated, told only the owner's words); `talk` (its talk list:
  agents it may message, and `owner`) and `boards` (boards it may use),
  empty by default (v79 — see COORDINATION).
  A NEW AGENT STARTS WITH `none` (v77): `Store::save_agent` stores it with
  the agent, in one transaction, under the oldest stamp
  (`start_with_no_memory` — so any clearance the owner sets anywhere wins,
  and older nodes, which read a missing clearance as `all`, receive it);
  a missing clearance reads as `none` (`MemoryLevel`'s default,
  `agent_clearance`) and `key_access` refuses its key (never revoking —
  `agent_cleared_for_none` stays false for it). The v77 migration kept
  what every agent the node HOSTED read, under the oldest stamp, never one
  known only from the directory (its host decides — so a late-upgrading
  node never widens an agent made since). A move goes only to a node that
  publishes `roles.agent_memory_opt_in` (`agents::MEMORY_OPT_IN_ROLE`, in
  `move_refusal` beside `roles.agent_charters`); one moved here from an
  older node without a clearance reads none. The Agents page and `hearthloom
  agents clearance` say a new agent starts with none and how to raise it.
  THE VAULT NEVER REACHES AN AGENT, at any level. Only the owner with the
  vault open changes a clearance (`/v1/agents/clearance`: `require_owner`
  + `agents_vault_open`; never an agent's key, an ember, a friend or a
  peer's request — the two system writers only narrow: an area limit set
  before v74 (`adopt_legacy_areas`) and a moved agent's own clearance,
  which the bundle carries with its stamp and `unpack` settles with the
  one held there by the same LWW as the leg (`agent_clearance_adopt` —
  never stamped now, or it would outrank a narrowing the owner made after
  the move began; and the node it left keeps the agent's governance row
  when it forgets it — `release_agent`, never `delete_agent` — since a
  narrowing made there after the bundle was packed reaches the new host
  only on that row; the charter travels and settles the same way, by its
  own stamp — see CHARTERS AND ENVELOPES)). A CONTENT LABEL (`ContentLabel`) is
  computed from the record when asked, never stored per row: compartments
  (area, source, linked Projects), writer (`episode_origin`, a note's
  writer) and whether outside text reached it (`not_owners_words_sql` +
  `OwnedWords`, the taint checks' judgement). `flow_check(labels,
  clearance, channel)` is THE ONE DECISION whether content may reach an
  agent, and every path that hands an agent content calls it: (a) the
  agent's KEY is bound to it (`grants.agent`) and `auth_middleware`
  enters its CURRENT clearance as the request's compartment filter
  (`agents::clearance::key_access`, resolved ONCE per request and kept in
  its extensions — the set form; `none`, an agent not living here, or an
  unreadable clearance refuse the key; a key that
  carries areas/compartments of its own reads what BOTH admit,
  `CompartmentFilter::and` — minting one with both is refused), and MCP
  checks every memory AND entity a read returned again under that same
  access (`check_read`, a
  backstop that returns nothing and logs a missing guard; graph reads
  guard both ends of an edge, `recall_day` included; `entity_labels`, like
  the other label reads, covers every id); no key is minted
  for a `none` agent and `enforce` revokes one it holds — only when the
  stored clearance READS as none (`agent_cleared_for_none`): one this
  build can't parse, or a failed read, refuses the key's requests but
  never revokes it (a revoked key doesn't come back); (b) BRIEFS: Ask's
  delegate (`propose_with`, from http `propose_from_ask` — only for an ask
  the OWNER asked: an ask's asker is the one the server named
  (`ask_log.asked_by` — `write_actor` on `POST /v1/query`, the owner on
  the stream), and another key's question, now or in an earlier turn, is
  outside text that taints, never the owner's words — so is an earlier
  turn recorded before v74, whose stored `actor` the request chose (no
  `asked_by`: `http.rs::not_the_owners_turn`); never read `actor` for
  this) labels
  everything the ask read — re-derived from its transcript and its earlier
  turns' (`transcript_reads`; only for an ask that hands work on or was
  tainted, on the blocking pool — `http.rs::ask_reads_when_needed`) —
  plus Ask's own words (`ask_wrote`: area
  unknown, so only an `all` agent of a vault-locked ask takes it), and a
  brief the check refuses is cut back to the owner's words (the request
  always last, an earlier turn it repeats left out — `owner_words_with`;
  each turn kept whole in its label, so dispatch rebuilds the same words;
  plus, for an
  agent with memory, references to the memories it may read, each
  checked alone and fetched under the agent's own scope — its
  compartments, the vault shut), with `brief_limited` on the task card;
  the labels of what the brief carries are kept (`brief_labels`) and THE
  RUNNER CHECKS THEM AGAIN, read fresh, against the agent's clearance as
  it is right before every start (`brief_at_dispatch` in `run_one`) — a
  clearance narrowed, or a memory moved into the vault, while the task
  waited cuts the brief back then; never dispatch a brief another way.
  So a brief never rests on what dispatch can't read again: every label
  but the owner's words is kept (`brief_labels_kept` never drops one; an
  ask that read more than `MAX_BRIEF_LABELS` is cut back at once), label
  reads cover every id (`episode_labels`/`note_labels` read in chunks,
  never the first N), and `flow_check` refuses record content with no id
  (`unlabeled`: a raw query, graph names — a traverse, or a day's view
  that shows entities or edges — a clipped result) on
  `Channel::Brief` at any clearance. NO ASK BRIEF AFTER A MAIL OR MOUNT
  READ: anything Ask read through a virtual-source handle (`vsearch`,
  `vfetch`, `vquery` — archived mail, the `gmail` source, HearthFS and
  other mounts, a numeric sidecar, here or through a lookup) is labelled
  `read_in_place` (`ContentLabel::read_in_place`, from `transcript_reads`)
  and `flow_check` refuses it on `Channel::Brief` at EVERY clearance, `all`
  included — it is read in place and its privacy judged only as it is
  read, so a privacy rule added before dispatch couldn't reach a brief
  quoting it. The brief is then the owner's words plus the memories the
  agent may open, and `brief_limited` says why (`cut_back`). A step read
  nothing only when the run recorded it failed (the transcript step's
  `failed`, from the call's outcome) — never by its text: a mounted file
  or a friend's answer can begin "TOOL ERROR", and a step recorded before
  `failed` existed counts as a read. A virtual-source lookup that FAILED
  still counts as a read, label and taint (`rlm::reads_in_place`): its
  error reaches the model and the source can write it (a sidecar's view
  naming a missing table, another node's error). The `outside`
  label "a mounted source (…)" a v74–v76 build wrote for the same reads
  counts too (`is_read_in_place`), so an older node's task is cut back at
  dispatch.
  A Project compartment widens to another Project only through the
  owner's own attach (`compartments::owner_attached`: the latest attach
  or detach of the pair in the mutations log — under any member of either
  one's merge group, since a record keeps the ids of its day and a merge
  rewrites neither it nor the edge — is an attach by a `human:`
  actor; the attach routes record other keys via `write_actor`) — a
  `contains` edge an import asserts widens nothing, and nor does an
  attach recorded before v74 (key without a stamp; the route then wrote
  the request's actor) until the owner attaches again. The attach is
  node-local, like the `contains` edge it makes (edges don't sync —
  store/sync.rs): on another node the Project has no repos and its
  compartment admits its own links only; the owner names the repo too
  (`project:<repo>` — repo Projects are minted by name from synced
  episodes) to clear it everywhere; (c) messages (`Channel::Message`, the
  sender's `talk`) and board entries (`Channel::Board`; `board_check` for
  the board itself) go through the same function (v79, see COORDINATION;
  an agent's own words carry `written_under`, `written_within`). It
  fails closed: a stored clearance that can't be read is `none`, an
  unknown compartment is dropped, content whose area isn't known never
  reaches a `compartments` agent nor, unless read with the vault locked,
  an `all` one. A new path that hands an agent content calls `flow_check`;
  never add a second rule beside it. The taint rule and `decide` are
  unchanged; tasks and asks also record `taint_labels`.
- **CHARTERS AND ENVELOPES: A CODING AGENT IS GOVERNED BY THE ENVIRONMENT
  IT RUNS IN (v75, core `store/charters.rs`, daemon `agents/envelope.rs`,
  `agents/chain.rs`).** A CHARTER sits beside the policy and clearance in
  `governance` (synced and journaled with them, but LWW by ITS OWN stamp,
  `governance.charter_at` (v76) — `charters::charter_lww` on the agents leg, ties
  to the greater stored form as the clearance's, a sender with no stamp
  changes nothing; a policy edit's `updated_at` never moves a charter and
  a charter change never touches `updated_at`, or one node's older copy
  would come back over a newer one — "Ask may use" switched on again; a
  move carries it with its stamp and `unpack` settles it by the same rule,
  `agent_charter_adopt`, never stamped by arrival; a stamp that isn't a
  real whole-second UTC time in the one form nodes write, or lies more
  than a day past the node's clock (`takes_stamp` — never judged by the
  stamp held: stamps taken one after another would climb past any limit,
  and a node that missed one in between would refuse the owner's next
  change, which the leg never sends again), is never taken — one carried
  without one only stands in for none — and one held that isn't a real
  time or lies more than two days ahead (`valid_stamp`, judged in Rust,
  never by its shape in SQL) loses to any taken and is never stamped
  past, or a stamp that sorted high would refuse the owner's next change
  on every other node; the owner's change over a stamp taken at the limit
  is stamped a second past it, which every node takes once its clock is
  within a day of it — a row whose charter stamp counts and is no more
  than a day behind the node's clock rides every agents page outside the
  cursor (`charters::sends_again`, in `agents_sync_export`), since a node
  that couldn't take it yet has moved its cursor past the page that
  carried it; only an agent-shaped id
  (`agent_id_shaped`, the one rule) holds one, and Ask uses no other;
  `Charter::merged`
  changes only the keys named; one that can't be read lets Ask use
  nothing and names no read command). A charter is set only for an agent
  whose host publishes `roles.agent_charters` (`agents::CHARTERS_ROLE`,
  `host_announces`; the charter route refuses otherwise): an older host
  drops it, and its migration would later grandfather the agent over it.
  Charter fields: role, strengths, `budget_usd`
  (budget.rs `check_agents` alerts at 80%/100% on the agent's priced runs,
  never stating the amount; `pause_at_budget`, default off, holds its
  queued tasks in `run_one`; a SUBSCRIPTION RUN COUNTS: the ledger keeps
  it at $0 as `subscription:<model>` — the Spend page and the node's own
  budget (`budget::check`) still count it so — but `budget::agent_spend`
  prices the same tokens for `<model>` by the same table (`http::priced`,
  then `pricing_for`) for the agent's budget, kept apart as the estimate
  the Agents page shows as "estimated (subscription)"; only what the run
  reported is used — never an endpoint or a credential),
  `read_commands`, `ask_may_use`. Only the
  owner with the vault open changes a charter, an envelope or a run secret
  (`/v1/agents/{charter,envelope,secrets}`: `require_owner` +
  `agents_vault_open`; `/v1/agents` is off the ember read list).
  "ASK MAY USE" IS ENFORCED WHERE THE TASK IS MADE: `propose_with` picks
  only among agents whose switch is on and refuses a delegate naming
  another (`refuse_for_ask`: a refused task, a denied dispatch approval,
  the card's reason) — never only in Ask's prompt, which lists just those
  agents with their charters (`rlm::agents_prompt_section`, built once per
  ask so the cached block stays byte-stable). The ENVELOPE is node-local
  (`config.envelope`, written only through `set_agent_envelope` after
  `Envelope::check`; a save keeps it, a move carries it and the node it
  lands on checks it again against ITS data home — `unpack`'s
  `checked_envelope`; one that can't hold there refuses the move, never
  stored as sent nor dropped, which would be the open default; unreadable =
  `strictest`, so one that doesn't read as an `Envelope` — a field of the
  wrong type, which `check` refuses, or null, which it takes as absent —
  refuses the move too). A MOVE GOES ONLY TO A NODE THAT KEEPS THE ENVELOPE AND
  CHARTER (`agents::move_refusal`): the receiver's node id — from
  `/v1/peer/pubkey` when this node sends, from the release request's
  `node_id` when it asks — must publish `roles.agent_charters` in the
  synced node list; an older build sends no id and would drop both (the
  agent unconfined there, and its later migration grandfathering Ask).
  It must also publish `roles.agent_memory_opt_in` (v77): an older build
  reads a missing clearance as `all`, and its later migration would keep
  that; `roles.agent_stop` (v80), `roles.agent_sees` (v87) and
  `roles.agent_given_note` (v92: whether the note given with a waiting job may
  still go is asked again before it starts); for a
  Codex agent also `roles.agent_codex_envelope` (`CODEX_ENVELOPE_ROLE`: an
  older build runs Codex and looks at no envelope), and for an Antigravity
  one `roles.agent_antigravity_envelope` (`AGY_ENVELOPE_ROLE`).
  `unpack` opens the sealed secrets and settles the clearance and charter
  BEFORE it installs the agent, and undoes the install if a later step
  fails, so a failed move never leaves the agent on both nodes. Envelope
  fields: network none|allowlist|open, write paths (never the data
  home, nor a path that leads into it or holds it through a link —
  `touches_data_home`, checked on save, and again when a run starts
  (`run_plan`: one that has come to lead there is never handed to the
  sandbox) and by `judge` — `Envelope::without_paths_into` — since a link
  can be made later), run secrets by name (`HEARTHLOOM_RUN_SECRET_<NAME>` → `<NAME>`;
  names that steer programs refused), sandbox. THE BRIDGE ENFORCES IT
  with Claude Code's own settings (`run_settings` via `--settings`, beside
  the unchanged `--setting-sources project --strict-mcp-config
  --permission-prompt-tool …`): `autoAllowBashIfSandboxed: false` (it was
  true before Claude Code 2.1.324 — a sandboxed command would skip
  Hearthloom), `allowUnsandboxedCommands: false`, deny rules only — NEVER
  an allow rule (it would skip the permission tool) — and the env is
  `child_env::inherited()` + exactly the named secrets (`run_env`); the
  governance MCP strips `dangerouslyDisableSandbox` from what it allows.
  WEBFETCH AND WEBSEARCH (no sandbox holds them) are judged by the envelope
  AS IT IS NOW, refused before any policy (`web_tool_outside`, in `judge`):
  under `allowlist` a fetch only from a host it lists, never a search;
  under `none` neither — so a network narrowed mid-run holds for them.
  BASH IS JUDGED BY WHAT IT COULD CROSS (`envelope::judge`, used by
  `decide_tool`): plain words only (core `plain_command_words`) — one of
  the charter's read commands crossing nothing is `read`, matched as the
  WHOLE command word for word (`read_command_match`; never a prefix: a
  word past an entry can make it write — `git log --output=F`, `uniq in
  out`, `git branch x`, `sed -n 'w F'` — and only the program knows
  which); anything else
  `files`, + `web` if it could reach a host the envelope doesn't allow, +
  `other` if it asks to leave the sandbox, decided by `decide_all`
  (strictest) — so nothing is looser than plain `files` unless the owner
  named it. A WRITE TOOL (`Write`, `Edit`…; no sandbox holds them — EVERY
  path a call names judged, `path` and each `…_path`, `named_paths`) aimed
  outside the working folder and the write paths — links resolved, a link
  to nowhere counts as outside, folders still to be made (the path's or
  an allowed root's) judged by the nearest that exists — is `other` +
  `files`; one aimed into ANOTHER RUN'S OWN FOLDER (`envelope::
  run_folders`: a procedure runs its approved files from one), or where
  that can't be told, is refused before any policy — as is one landing on
  the working folder's own `.claude/settings{,.local}.json` (where they
  land, any case, or a hard link: `on_own_settings`) — and every sandbox
  denies those folders too (`deny_run_folders`, as written and resolved; a procedure's profile and
  binds allow only its own again). Where a write tool's path lands is
  walked IN A CHILD PROCESS given two seconds (`envelope::written_at`,
  once per call; a walk that doesn't finish can't be told, remembered
  30 s): the path is the tool's choice and can pass through a mount that
  never answers (`dead/../x` goes through `dead`) — never walk it on a
  thread of the daemon. So is every ROOT it is compared with
  (`envelope::root_at`: the working folder, the write paths, the run
  folders — any can be on such a mount). The walk names a folder that
  exists as the disk does (`realpath`; `cd -P`/`pwd -P` keep the spelling
  given, so on a case-insensitive disk `agents/SCRATCH` would pass for a
  folder other than `agents/scratch`); no `realpath`: can't be told. What the platform
  can't hold is UNENFORCED (`enforcement_with`: sandbox off, unavailable —
  Linux without bwrap+socat — or widened by the folder's own
  `.claude/settings.json` (the commands Claude Code runs itself —
  `statusLine`, the credential helpers —, `env`, and the sandbox's socket,
  port and proxy settings count too — `folder_review`; HOOKS DON'T: every
  run's settings set `disableAllHooks`, which outranks the folder's own,
  its `false` too — checked with Claude Code 2.1.330 — so a folder with
  hooks holds and its card says they're off, `HOOKS_OFF_NOTE`; never drop
  `disableAllHooks` from `run_settings` without counting hooks again),
  which is read in a child process given two
  seconds (`child_env::run_within`, the `mount_alive` pattern: never on a
  thread of the daemon) — `.claude` can be a mount that never answers — without
  following a link: anything but a plain file in a real `.claude` folder,
  over 1 MB, or a read that doesn't finish (remembered 30 s) counts as
  widened, `envelope::folder_settings`):
  under `none`/`allowlist` EVERY command but a
  read command is `web` — `reaches_network` only spots well-known programs, so absence
  from it is never evidence; the page says so. A RUNNING TASK IS JUDGED BY
  WHAT ITS PROCESS WAS STARTED WITH: the bridge records the run's envelope
  and enforcement (`envelope::launch`, in memory, forgotten when the run
  ends) and `for_run` counts a call as held only where the run was held
  AND the envelope now would be, within no more than it allows now; no
  record = nothing held. Never judge a running process by the envelope as
  it is now alone. THE FETCH ENVELOPE (`preset = fetch`): network as set,
  no secrets, no record key, the sandbox always on, writes only in
  `<home>/agents/scratch/<task>` (a write tool aimed elsewhere is refused
  before any policy; Claude Code's sandbox also leaves its per-user temp
  folder writable, so the run gets `TMPDIR` and `CLAUDE_CODE_TMPDIR` set
  to the scratch folder and its settings deny the system's shared temp
  folders — `envelope::fetch_temp`), and READS only its scratch folder of
  what Hearthloom holds — the data home holds the record, every other
  run's MCP config with its agent's record key, and other fetches' scratch
  folders — and none of the account's files: its settings set
  `blockReadsOutsideWorkingDirectories` (Claude Code's read block, which
  also keeps sandboxed commands from the home folder and the other roots
  of user files, `~/.git-credentials` included, save the working and
  temp folders; it doesn't reach them when the start folder's path holds
  `*`, `?` or `[` — as written or where its links lead, the folder the
  process runs in — so `run_plan` never starts a fetch there,
  `envelope::glob_in_path`) and the
  sandbox's `denyRead` = the data home, `allowRead` = the scratch folder
  (`envelope::fetch_reads`), and `judge` refuses before any policy every
  call that names a path outside it (`file_path`/`notebook_path`/`path`,
  links resolved) or an absolute/`..`/brace/backslash file pattern (`fetch_reaches_out`);
  `run_plan` refuses to start one where the sandbox
  can't hold it, and a fetch's command is refused while nothing holds it
  (or it asks to leave the sandbox); its output is DATA with `output_labels`
  (outside text + what its brief carried). One acting task may take it
  (`chain::propose`, owner only) only through `flow_check` — on the labels
  read again where and when it is handed on (`labels_read_again`, as
  dispatch does: they were recorded where the fetch ran, and a label's
  Projects are that node's ids), quoted inside
  defused `<fetched>` tags (`chained_brief` fits `TASK_BRIEF_CHARS` whole, so the closing tag is never cut), handed on ONCE (`claim_chained_task`: one store operation), and is then TAINTED by it — `decide` and the
  taint rule are NOT relaxed; trusting labelled chains is a later,
  separately reviewed change. EVERY node of the owner's seen in the last
  30 days must publish `roles.agent_presets` (`chain::presets_unknown_to`,
  over `agents::nodes_lacking`) — the agents' hosts AND the hub a task
  passes through: an older hub keeps only the columns its build knows, so
  the fetch task would reach its host with no preset and run with its
  agent's secrets and record key. The node this one syncs through counts
  however long ago it was last seen (a hub before 0.5.74 announced itself
  only at start): each sync cycle asks it which node it is
  (`agents::check_relay`, `/v1/peer/pubkey`'s `node_id`, noted per paired
  address), and one not asked yet, or that gives no id, counts as lacking
  the role (`relay_lacking`). A chain is refused while one doesn't; a
  fetch or chained task already queued waits ("waiting: for nodes to
  upgrade", `run_one`) and never runs without its preset. A new node-list
  role is a plain boolean, and stays out of `announce_fingerprint` (the
  version there already changes with it).
  A new path that runs an agent goes through `run_plan`; a new way to
  classify a tool call goes through `envelope::judge`.
- **STANDING ORDERS: ONE RUN PER SLOT, ON ONE NODE, GOVERNED LIKE ANY
  TASK; A MOVE PAUSES THEM; A PROCEDURE RUNS THE APPROVED COMMIT FROM GIT (v78, core
  `store/orders.rs`, daemon `agents/orders.rs` + `agents/procedure.rs`).**
  Only the owner with the vault open makes, changes or deletes an order
  (`/v1/orders*`: reads `require_owner`, changes + `agents_vault_open`; off
  the ember read list, in no key table). An edit is read, compared and
  written in ONE transaction (`order_update`) and refused when the order
  changed since the look it was made from (`OrderIn::based_on`, the WHOLE
  row `checked_input` read — never its stamp alone: the mirror settles a
  same-stamp tie to the greater copy, so a peer's change can keep it): a
  pause, a move's pause or a peer's change landing in between is never
  written over. The scheduler never writes the
  order row (its LWW stamp is the owner's, and a move's pause): its anchor
  is read from the runs. AN ORDER RUNS ON ONE NODE, ITS `host`: the node
  it was last SWITCHED ON on (made on, resumed, given to another agent —
  `checked_input` → `switch_on_here`: only where the agent lives and the
  agent directory names this node; the store records `host` and
  `resumed_at`, the clock; a resume where the agent lives moves an order still on for another node here). A run is made (`create_order_task`) and started
  (`Store::start_agent_task`) only while the order STANDS for that node —
  on, its agent's, `host` = the node, the directory there naming it live
  (`ORDER_STANDS`) — checked IN THE SAME STORE OPERATION as the write, so
  a pause can never be passed; never fire or start a run another way.
  Every version of the row names one host, so no answer, a lost one, two
  moves at once or a refusal can't make two nodes fire one order. A RUN is
  an agent task with `order_id` + `order_slot` and the id
  `order_task_id(order, slot)`, made only if absent — never a random id.
  Only the host fires (`orders::tick`, `Host::Here` + `host`); elsewhere it
  waits and a quiet host is escalated. A procedure's run is decided only where its agent is hosted now and the order runs (`fire` refuses a directory copy and a row a move left behind: the envelope is node-local). SWITCHING AN ORDER OFF (pause,
  delete, another agent, a move) cancels its runs that haven't started
  (`cancel_unstarted`, denying the approvals they wait on, each stamped past its own), and a resume starts fresh: no slot before
  `resumed_at` runs, and a run keeps the GENERATION it was made in
  (`agent_tasks.order_gen` = `ORDER_GEN`, `<host>@<resumed_at>`, read in
  the transaction that makes it; every switch-on stamps its node's clock,
  past every `resumed_at` that host gave the order before — node-local,
  `since_on` — so A, B, then A again in one second never names A's first
  generation again; never past ANOTHER host's stamp: its clock can be
  ahead, and `resumed_at` is where the schedule counts from) — one made in
  another is cancelled at start and never counts as open. Never compare a run's `created_at` with `resumed_at`: the old
  host's clock can be ahead, and stamps have whole seconds. A MOVE PAUSES THE AGENT'S ORDERS:
  `agents::pack` (push and pull alike) FIRST records the bundle out
  (`MovesOut`, node-local, `store::MOVES_OUT_KEY`) and marks this node's
  directory entry leaving (`publish_agent_here`, only over its own) — from
  then no task of the agent starts here, a standing order's run or any
  other (`start_agent_task` reads that record in the same store operation
  as the start, `NotHere`, left queued; never the directory alone: a peer
  can send back a live copy of this node's entry under the leaving entry's
  stamp, and the directory's tie goes to the live entry — an ordinary task
  whose agent the directory says lives elsewhere or is leaving is
  `NotHere` too) — THEN calls
  `pause_agent_orders` — every order of it off, journaled, its stamp moved,
  its unstarted runs cancelled, refused while a task of it runs (a run in
  flight finishes there, before the move; the agent then stays,
  `keep_after_refusal`) — so no start slips in between the check and the
  move. Never check before marking; `unpack` pauses them too
  before the agent lives there. They run again only once the owner resumes
  them on the node it landed on. A move carries no runs, no positions and
  no hold: never add a cross-node hold, release or hand-over protocol for
  orders. The directory decides where things run: a node names itself an
  agent's host only by making it or taking it (`unpack`), or after a
  definite refusal of its move while no other bundle of it is out
  (`keep_after_refusal`: each `pack` records its `move_id` node-locally,
  `MovesOut`, cleared only by taking the agent back — never by forgetting
  it once it landed elsewhere: it is what keeps a task of it queued there
  from starting while the directory still names that node — a
  pull's lost answer can still be installed there, so a refused push
  never names this node again while one is out; and while one is out,
  every other bundle goes to the SAME node, by its public key —
  `MovesOut::may_go_to` — since a node that never took the agent from that
  stay would take a late bundle of it). Each bundle names the
  STAY it ends (`after`: the move that brought the agent to the node that
  packed it, `origin` for one made there — `Stays`, node-local, every stay
  kept), and `unpack` refuses a bundle of a stay it already took the agent
  from: of the bundles one stay hands out, one lands — a late one, after
  the agent came back and its `MovesOut` was cleared, is refused. Installs
  take turns, and a stay is recorded as taken only in the transaction
  that names the node host (`publish_agent_recording`): a node that stops
  part-way took nothing, and a fresh bundle of that stay lands — never by a
  restart, a rename or an edit (`publish_all`/save use
  `publish_agent_here`, never over another node's entry or its own leaving
  one); a tie of stamps settles to the live entry, then the greater node
  id (`agents_sync_apply`); and the runner starts tasks only of agents the
  directory names here. Only the LATEST slot at or before now past the
  anchor is due (`Schedule::due`): a missed slot runs once. NO RUN STACKS
  BEHIND AN OPEN ONE, of any kind (scheduled, trigger, now, inputs, fix):
  ONE RULE (`open_runs_sql` — made, waiting or running in the order's
  generation, or running in any) read in the transaction that makes a run
  (`create_order_task` makes none while one is open) and in the one that
  starts it (`start_agent_task` cancels a run whose order has another open
  — one another node made from its older view arrives queued); the callers'
  own looks (`run_now`, `inputs_changed`, the scheduler) only word the
  refusal. Every run goes through `agents::hand_over` →
  `dispatch` (policy, taint rule, daily limit); "Ask may use" is the one
  thing that doesn't apply. Its brief is the owner's words; a trigger adds
  IDS ONLY, each admitted by `flow_check` for the agent (a trigger whose
  memories it may not read never fires), and the runner re-checks the
  labels at start. WHAT A TRIGGER CONSUMED IS THE ORDER'S
  (`order_consumed`: `episode:<id>` / `notice:<id>@<ts>`, written in the
  same transaction as the run — a memory kept for good (an episode trigger
  looks at every memory that arrives, however old), a notification
  `CONSUMED_DAYS` (none older is looked at) — carried by a move in
  the bundle — node-local by design: only the host fires it) and every look
  leaves it out, however many runs ago; a notification raised again is a
  new event. WHAT EVERY RUN RAISES ITSELF NEVER STARTS ONE: every agent
  run's end notifies (origins `system:governance`, `system:orders`) and
  publishes `operational.changed` and `notification.created`, so no trigger
  names them (`RAISED_BY_RUNS_ORIGINS`/`_TOPICS`: refused by
  `Trigger::check`, out of `TRIGGER_TOPICS`; one saved before never fires
  and its order says why, and `checked_input` keeps it unchecked only for
  an edit that doesn't name it and leaves the order off — so a pause always
  goes through, and it is never switched on with it) — a run would start itself, or two orders each
  other, for ever. The node-local mark (`orders::TriggerMark`) is only where to
  look next — since when (`resumed_at`: a resume starts it afresh), the
  episode rowid looked at, the topic last seen — saved once the run is
  made; with none it watches from when the order was switched on
  (`episodes_rowid_before` walks back in batches, the lock let go between
  them). It NEVER MOVES PAST A MEMORY THE LOOK WASN'T SHOWN: the store's
  look stops at the last id it returns when its limit cut the list
  (`episodes_after_rowid`), and a look with more to hand on than one run
  takes stops before the first it left. A REPORT is the agent's memory (`record_outcome`: trust `agent`,
  writer `agent:<name>`, origin task, `output_labels` on the task, filed
  by `report_place` in the agent's compartment; every compartment
  clearance holds the agent's own reports of runs started under it as it
  is now — `agent_tasks.clearance_at`, `with_own_reports`, both twins) —
  never the owner's words. A REPORT IS FILED BY THE CLEARANCE ITS RUN
  STARTED UNDER, never the one held at its end: only while the agent still
  holds that one (`agent_task_clearance_unchanged`) is the report placed by
  it; a run whose clearance changed while it ran, or can't be told, files
  its report in the vault (no agent reaches it at any level) — placed by
  the narrower one, its area would let that area's agents read what the
  run read under the wider. ONE START PER TASK: `start_agent_task` moves
  only a queued task to running, keeping the harness the run starts on
  (`agent_tasks.harness`; `procedure` for a procedure). Only STARTED runs
  set `started_at`, the window "this source is mine" reads; never give an
  order or a waiting run one. A PROCEDURE RUNS THE APPROVED COMMIT, READ FROM GIT, NEVER THE
  WORKING TREE (`procedure::export`): each run fetches that one commit
  from the folder's repository into a fresh object store in its own run
  folder (`git fetch --depth=1`, protocol v2 — the receiving side hashes
  every object, so an object rewritten in the folder's store under the
  approved id fails the fetch), with replacement objects and grafts off
  (`GIT_NO_REPLACE_OBJECTS`, `--no-replace-objects`,
  `core.useReplaceRefs=false`, `GIT_GRAFT_FILE`) — and EVERY git in the
  folder with no lazy fetch and no transport (`procedure::confine`:
  `GIT_NO_LAZY_FETCH`, `GIT_ALLOW_PROTOCOL`, `file` only for this fetch,
  whose upload-pack gets none; no credential helper, askpass or ssh
  command: a promisor remote the folder names would run its own) — and writes its files raw
  (`ls-tree` + `cat-file --batch`: never `git archive` or a checkout, which
  apply filters the folder's config names) — no path out of the tree, no
  link out of it (each link's whole chain followed through the commit's
  own links, never on disk — `resolve_in_commit`: `d/up -> ..` lets
  another link that reads as inside climb out — and going on only through
  the commit's own folders and links, spelled as it spells them: on a
  case-insensitive disk `D/UP` is the link `d/up`; a link's folder is
  reached through no link on disk, and what was written is read back —
  two names that are one name on the disk refuse the commit), no
  submodule, at most 20,000 files and 256 MB — then runs the script from
  there. ITS FILES AND FOLDERS ARE READ-ONLY for the run, to it too
  (`procedure::seal`; written read-only, read back after sealing; the run
  writes in its temp folder and the working folder; `remove_run_dir`
  unseals through descriptors, stopping at a link, never following one a
  leftover process swapped in): a write tool decided on a path whose link
  is swapped later is refused by the system when it runs — which root
  passes, so A PROCEDURE NEVER RUNS WHERE THE DAEMON RUNS AS ROOT
  (`procedure::runs_as_root`, the run refused and escalated; the agents it
  starts run as root too). Its run folder is its own for
  the whole run: no other run's write tool or sandboxed command reaches it
  (see the envelope's write tools); a process
  that runs outside every sandbox can write anything the account can, the
  daemon's own files included, and only the decision that let it run
  stands in its way (an unenforced procedure is `other`, an unsandboxed
  command is judged as unheld — both ask by default). Planning a run reads
  nothing in the working folder (bubblewrap's `--ro-bind-try` finds its
  settings) and probes the envelope's write paths with `mount_alive`, off
  the runtime. Every git call has a deadline
  (`child_env::run_within`) after `mount_alive`. An edit in the folder
  changes nothing that runs, so nothing guards the working tree; a commit
  that can't be read refuses the run (`UNAVAILABLE_PREFIX`, escalation
  `commit`) until the owner approves one (`orders::approve`: a commit id
  holding the script as an executable; `diff_summary` keeps the CLI's file and line counts). The dashboard reads
  `GET /v1/orders/{id}/procedure?commit=<full-id>&file=<index>` behind the
  same owner + vault gate as approval, on the scoped blocking pool.
  `procedure::review` compares committed trees and reads bounded blobs with
  the same confined, deadline-limited git calls, never working-tree files;
  first approval shows whole files, later approvals show per-file diffs.
  Content and filenames use `unseen::reveal`. Binary, oversized, submodule
  and unreadable content is named as not shown, alongside unopened files
  on the approval control and confirmation. Approval submits that exact id. Its process starts
  `.env_clear().envs(child_env::inherited())` + only the envelope's run
  secrets, in its run folder (`HEARTHLOOM_WORKDIR` names the working
  folder, writable), with a temp folder of its own, a time limit that
  covers its output too (the pipes are read only until the deadline) and
  bounded output. NOTHING IT STARTS OUTLIVES ITS RUN: it starts a SESSION
  OF ITS OWN (`own_session`: `setsid` — a new process group, named by its
  pid, with no controlling terminal), and that group is killed at EVERY end
  — a stop, the deadline, and a script that exited on its own leaving a
  child with its output closed — ALWAYS BEFORE ITS PROCESS IS WAITED ON:
  the end is seen without reaping (`child_env::ended_unreaped`, `waitid`
  with `WNOWAIT`), the group killed while the zombie still holds its pid
  and so the group's id, and only then is it waited on; `kill_group`
  signals nothing once the leader was reaped (`unreaped_child` — its pid
  and the id are free then, and could name another process's group).
  Never wait first and signal after. Never give bubblewrap `--new-session`: it
  puts the script in a group of its own, which `kill_group` misses
  (`--die-with-parent` kills only the script, never its children); the
  run's own session already keeps the terminal out of reach. The runner's
  backstop (`expire_overdue`) fails a procedure still marked running only
  past `procedure::LONGEST_RUN_SECS`, never by its agent's time limit. Its
  envelope
  is held by `sandbox-exec`/bubblewrap only when the sandbox is on and
  possible and the network is `none` or `open`; ANYTHING ELSE IS
  UNENFORCED and decided as `other` (`procedure::classes`), shown on the
  order and its card, and a run whose envelope holds less at start than
  when it was decided doesn't start. Its output is outside text unless
  the run was HELD to no network (network `none` AND enforced: decided as
  `files` alone — `procedure_output_label`), with secret values scrubbed.
  A failure wakes the
  agent (`orders::propose_fix`: same slot, kind `fix`, stderr's last lines
  in a defused `<procedure-output>` fence only if `flow_check` admits the
  failure's report memory, cut to fit `ORDER_BRIEF_CHARS` so the fence and
  the ask survive, tainted when the output is outside text).
  Escalations raise once per `order:<id>:<kind>:<day>` (origin
  `system:orders`, `notification_exists` first — re-raising would mark it
  unread). A new kind of run, trigger or escalation keeps all of this.
- **COORDINATION: AGENTS TALK ONLY THROUGH HEARTHLOOM, NAMED BY THE SERVER,
  DECIDED, FLOW-CHECKED, AND TAINTING THE READER (v79, core
  `store/coordination.rs`, daemon `agents/coordination.rs`).** ONE TOOL SET
  for every agent however it runs (bridges, pull-mode keys, later Claude
  Code sessions — whose messages arrive through the same inbox): `inbox`
  (list | read | acknowledge), `send`, `board` (read | add | update_section
  | propose_post) — modes are parameters (`TOOLS`, `INBOX_MODES`,
  `BOARD_MODES`, pinned by `coordination_tests.rs`); never add a tool or a
  harness-specific path. A key sees only what its agent's clearance allows
  (`tools_for`: none for a key that isn't an agent's or is refused; `inbox`
  for an agent's; `send` only with a talk list; `board` only when a board
  it names exists and passes `board_check` — `usable_board`), and
  `call_tool` refuses a hidden one as unknown — `tools/list` and
  `tools/call` must agree. EVERY READ IS UNDER THE REQUEST'S ACCESS
  (`reader_for`): the agent's clearance narrowed to the `KeyAccess` the
  middleware resolved — a key with a limit of its own reads no further
  through these tools than through the memory tools (its compartments by
  name are those both name, `CompartmentFilter::common_labels`); never
  read for a coordination call by the agent's clearance alone. THE WRITER IS THE SERVER'S: the key's agent
  (`agent:<id>`), the owner (`owner`, HTTP/CLI only) or a system origin —
  never a sender, writer or actor the call names. THE TALK LIST is the
  clearance's `talk` (agent ids and `owner`, `talk_shaped`; empty by
  default; owner + vault to change, `/v1/agents/talk` or the clearance
  route); a send off it is REFUSED AND RECORDED (a `refused` row with why).
  Every agent write is decided (`decide`): a message `communicate`, a board
  write `write_record` HOWEVER IT ARRIVES (the `board` tool, or `send` to
  `board:<name>` — `BOARD_WRITE_CLASS`), under the writer's policy, its
  charter (budget pause → held) and its taint — an agent running no task
  Hearthloom started counts as tainted (`writer_taint`, the
  `taint_if_unseen` rule) — sent/live, HELD for the owner (☰ → Agents, the
  board) or refused. `decide_held` checks an approved message AGAIN AS A
  MESSAGE (`may_still_send`: the sender's talk list as it is now must still
  name the recipient, owner included, and `Channel::Message` on its labels
  read again) — never as a plain read. A Claude Code permission prompt lets
  `send` and board writes through (`decided_on_arrival`, recorded `auto`)
  so the owner is asked once, where they land; reads (`inbox`, board
  `read`) are decided at the prompt, BY WHAT THE CALL DOES
  (`agents::classify_call` → `coordination::class_of_call`, what
  `envelope::judge` uses: a `board` call in mode `read`, or none, is
  `read`; any other mode, or a `send` to a board, `write_record`) — never
  by the tool's name alone.
  LABELS TRAVEL WITH THE WORDS: an agent's words carry the clearance it
  wrote under (`ContentLabel::agent_wrote`, kind `AGENT_WORDS`,
  `written_under` — its own clearance, never a key's narrower limit; NOT
  KNOWN, `None`, while a task it runs started under another clearance,
  `words_label` + `Store::agent_runs_under_its_clearance`: that task can
  hold what the old one let it read) plus EVERY running task's taint
  labels; `flow_check`
  admits them for a `compartments` reader only from a writer cleared for
  no more (`written_within`: none, or compartments it holds too — an
  unknown clearance, `all`, or one more compartment is wider), for `all`
  (written with the vault shut), never for `none`. WHAT A BOARD HOLDS
  NEVER LEAVES THE BOARD'S READERS: reading a board — and reading a message
  or entry that carries one — records the board on the reader's running
  tasks (`carry_boards` → `Store::label_agent_task`: a `BOARD_WORDS` label,
  `ContentLabel::board_read` — name, ONE compartment, area — kept with
  `taint_labels` WITHOUT tainting, the board's text being the owner's;
  recorded before anything is handed over, and a label that can't be
  recorded hands nothing over), so everything the agent writes next
  carries it — and so does a board its accepted brief carries
  (`brief_labels`: an ask that read a board's index delegated it;
  `boards_carried`, read by `writer_taint` and `report_place`, which reads
  the task as stored when the report is filed, never the runner's copy
  from its start) — and `flow_check` admits a `BOARD_WORDS` label, at ANY
  level and by any channel, only for a reader cleared for that board
  (`board_cleared`: its `boards` names it and it is cleared for the
  compartment, as `board_check`); one naming no board reaches no one. So
  a talk-list peer the board doesn't name is refused, `summary_area` (no
  boards) files the thread in the vault, and `report_place` files the
  run's report in the vault. An agent running no task Hearthloom started
  carries every board it may use (`boards_it_may_use`: nothing records what
  it read of them); a running task whose record can't be read adds a board
  label no one is cleared for (`unknown_board`). `note_labels` labels a
  board note `BOARD_WORDS` too (Ask reading a board's index — read as a
  note, with its indexed agents' entries' labels, `board_index_labels`), and
  `labels_read_again` reads board labels again by note id. Stored rows always read
  as carrying their writer's words (`carried`: a row that lost its labels
  never reads as carrying nothing). A message the recipient can't hold is
  REFUSED, never trimmed (`Channel::Message`, at send, on its labels read
  again); every message and
  entry is checked AGAIN as read (`labels_read_again`) and withheld if it
  can't reach the reader now — the reader's OWN earlier words too — and a
  withheld entry shows neither its section's name nor a proposal's target
  (`entry_json`: writer-chosen words); reading one that isn't the owner's
  words TAINTS the reader's running tasks (`taint_reader`; a taint it can't record withholds the words) — only the
  words of the task running now don't, and only while it is the ONE task
  its agent runs (`from_this_run`: an earlier task's context isn't this
  one's, and an agent's key is shared by its tasks, so with two running a
  read can't say which one reads — nor a write which one writes: words
  written while two ran name no task, `writer_taint`, and taint whichever
  is left). Push delivery puts REFERENCES (ids, senders) in a run's brief
  (`with_inbox`, in memory, never stored, not for fetch tasks or
  procedures); bodies reach a model only through `inbox`/`board`, inside
  defused fences (`fence::outside`), unseen characters dropped (MCP's
  `for_model_text`). Messages sync on /v1/sync/messages (peer scope; a
  page holds every row of its last relay stamp — one statement, a trim,
  stamps many rows alike — `messages_since`); LWW by `updated_at`, BUT
  WHAT ONLY EVER MOVES ONE WAY IS MERGED FROM BOTH COPIES whichever wins
  (`merge_for_good`: read and acknowledged — the earlier time —, filed,
  trimmed): stamps have whole seconds, and a read in the second of the last
  change would otherwise lose the tie to the unread copy; never rely on
  the stamp for them. A read, an acknowledgement and a trim are recorded
  in the mutations log under who made them (`message_mark`,
  `messages_trim` take an actor — law #4). A
  settled thread is filed as the agents' words (source `coordination`,
  trust `agent`, `summary_area` on its labels READ AGAIN when filed: in
  the area only when a reader cleared for that area alone could hold
  everything in it, else the vault); A THREAD THAT SETTLES AGAIN is filed
  in full under `thread:<id>#r<n>` (`thread_summary_ref`: `n` the
  settling messages it has had, sent or trimmed — a count that only grows;
  `coordination` is in `REVISIONED_SOURCES` and `OWNER_ONLY_SOURCES`),
  putting the earlier summary behind it — never dropped as a duplicate —
  and only the settling messages it read are marked filed: the messages
  and the ref are read in ONE hold of the store (`thread_snapshot`), so the
  revision counts exactly what was read. A thread is due while a settling
  message is unfiled OR the summary its settling messages would get isn't
  stored (`threads_to_summarise`, `SUMMARY_REF_SQL` — never by the filed
  marks alone: two nodes apart can each file a different settling under
  one revision, and once they meet every mark is set while no summary holds
  them all) — unless a mark already NAMES that summary (`summary_marked`),
  even while another settling message here is unmarked (its mark can come
  on a later page), and read again in the snapshot the filing reads (a mark
  can arrive after the listing): another node filed it and its memory
  comes on the episode leg, and rebuilt here from
  messages whose context was trimmed since it would take that memory's id
  with less text and the fuller copy would be dropped. `tend` files
  each thread on its own (`file_thread`: one that fails is logged and tried
  next pass, in no fixed order, `threads_to_summarise`) and trims
  messages after `MESSAGE_KEEP_DAYS` whatever a thread did. BOARDS are notes
  of kind `board` (`BOARD_KIND`) with a name and ONE compartment, made only
  by the owner (`create_board`; `create_note_kind` refuses the kind); an
  agent sees one only when its `boards` names it AND it is cleared for that
  exact compartment (`board_check`; `all` is cleared for every one); a
  vaulted board never reaches an agent. Agents read boards only through
  `board_by_name` + `board_check` (it reads past the guards on purpose) and
  the file only through `read_note`. A BOARD REACHES NO KEY BUT THE
  OWNER'S THROUGH THE NOTE SURFACES: the middleware marks every request by
  a key that isn't the owner's (`ReadScope::not_the_owner`, carried across
  threads like the viewer) and every note reader uses `Store::note_guard`
  (`scope_guard` + no board) — a new reader of `notes_index` that serves a
  request uses it too; raw SQL for such a request (Ask's `sql`, which a
  key allowed to ask reaches) reads locked and through
  `BOARDS_HIDDEN_SHADOW_VIEWS` (notes_index, notes_fts, note_mentions with
  no board); friends never get one (`network_notes`, `item_scope`). And what a board holds reaches the record ONLY IN THE
  VAULT — its snapshot (the owner's words) and its trimmed log (the
  agents') — since no memory's area, source or Project can say which
  agents a board names. AN AGENT NEVER REWRITES A BOARD:
  `update_note_as` and `set_note_status` refuse an agent actor on one, so
  the rule that an agent's edit makes the whole note agent-written never
  reaches a board (it still applies to every other note). Entries keep
  their writers (the owner's stay the owner's words); a section the owner
  last wrote is never replaced by an agent (`section_writer`); which row
  is a section's current text is decided alike on every node
  (`SECTION_NEWEST`: time, then the owner's before an agent's, then id —
  never rowid; entry ids are time-ordered, `entry_id`); A BOARD'S ENTRIES
  ARE READ NEWEST FIRST, A PAGE AT A TIME (`board_entries_page`: the view's
  filter — `EntryView::Live` for an agent, `Untrimmed` for the owner —
  BEFORE the limit, `BOARD_PAGE`, `before` an entry id, `earlier` the next
  cursor; counts by `board_counts`) — never the oldest N, nor filtered
  after the limit; the owner's clients page back too (Notes' "earlier
  entries…", `hearthloom board show --before`), and the owner's route
  counts what waits over the whole board (`counts`) so both say when a held
  entry sits on an earlier page; a board's
  search index holds its file and its NEWEST live entries
  (`INDEX_ENTRIES`, the earlier ones counted) one a line, each
  naming its writer (`board_index_body`, written again on every entry
  change, owner edit, restore and mirror apply, and for every board when
  the daemon starts, `reindex_boards`, so an index an earlier build wrote
  doesn't wait for its board to change: a board whose index can't be
  written then is taken out of the index and the rest are still
  rewritten, and a node that can do neither doesn't start — what the
  Notes search and Ask read as the board) — but an entry whose labels name a memory, note
  or entity (or the vault, or can't be read) only by its writer
  (`indexable`): such a memory can move into the vault after the index is
  written, which nothing writes again then, while the board reader checks
  the entry's labels as it is read; a board's
  snapshot holds only the owner's words (the file + ALL the owner's live
  entries, `board_owner_entries` — never the capped `board_entries` —
  trust `self`), filed under its version and its owner entries' ids
  (`board_snapshot_ref`), and a quiet board is due whenever the snapshot
  its state would get isn't stored (`settle_notes` — never by stamps: a
  peer's entry can be stamped before this node's last snapshot); trimming (owner, or archiving the board) files the log as
  the agents' words (`board_trim`) and empties it, keeping
  each section's current text — NEVER A HELD ENTRY (it waits for the
  owner), and NOTHING EMPTIED THAT ISN'T FILED: rounds (`trim_plan`, as
  much as one memory holds; `trim_round`) file what they read, then empty
  each entry in one transaction ONLY WHILE IT IS AS READ (status, text,
  labels, outcome, stamp) — one approved, marked posted or replaced in
  between stays for the next trim, whose memory is named by WHAT it files
  (the entries and each one's line, never their ids alone, or the next
  round would find the earlier memory under its name and keep that); the
  cutoff is read as the instant it
  names (`trim_cutoff`: any RFC 3339 time to whole-second UTC, rounded up)
  — never compared as the text given; `propose_post` is a marked entry the owner
  marks posted/dismissed — Hearthloom posts nothing. Routes
  (`/v1/agents/messages*`, `/v1/agents/talk`, `/v1/boards*`,
  `/v1/board-entries/*`) are the owner's (`require_owner`; talk + vault),
  off the ember read list, in no key table. A new coordination path keeps
  all of this.
- **AGENT RECIPES COMPILE TO WHAT EXISTS; CHECKS ARE FROZEN AND ANSWERED
  BY THE HOST OR THE OWNER (v82, 0.5.102; core `recipe.rs`,
  `store/checks.rs`; daemon `agents/recipes.rs`, `agents/checks.rs`).** A
  recipe is a note of kind `agent-recipe` (`AGENT_RECIPE_KIND`), owner-only
  like an Ask recipe (`owner_words_kind`: only native origin makes one, an
  agent's edit demotes it for good) — its filled-in text becomes a brief AS
  THE OWNER'S WORDS, so never let another origin, an import or a fork make
  one. Its block is a REQUEST: `needs` are decided by `dispatch` like any
  task's (a `never` refuses the draft and the run), `agent` is a preference
  the owner's pick overrides, `schedule` a suggestion; a recipe grants
  nothing, adds no route, sets no envelope. A draft is pure (`recipes::
  draft`, nothing written); a run makes a task through
  `create_agent_task_labelled` + `dispatch`, or an order through
  `checked_input` + `order_create` — never a path of its own. A RUN MAKES
  WHAT ITS DRAFT SHOWED: the dashboard sends the draft's digest, objective
  and agent (`RunIn::expect_*`) and a run whose draft differs now is
  refused. A recipe IN THE VAULT makes a `sensitive` task (its text is the
  vault's; the check route needs the vault open for it, and its
  notifications name nothing of it) and never an order (orders have no
  vault); a recipe with no schedule makes no order. An agent is picked by
  id first, by a name only when one agent has it (`choose`). Recipes
  never call recipes. Field values are checked by kind and may not hold
  `{{`/`}}`; a text value is one line. CHECKS (`agent_tasks.checks`) are
  set ONCE (`set_task_checks`, refused when any are held) by whoever makes
  the task — a recipe, or `create_order_task` copying `orders.checks` in
  the same statement (never for a `fix@` run) — and the agents leg keeps
  the first a node holds (`FROZEN`); their answers only fill in, merged
  answer by answer from both copies whichever row wins (`MERGED`,
  `checks::merge_results`: an answer that tells beats one that can't, the
  earlier of two stands). The HOST answers `file` checks when a run ends
  well (`checks::after_run`, after `record_outcome`, on both end paths):
  a regular non-empty file inside the agent's working folder, `realpath`ed
  and refused if it leads out, written no earlier than the task was made
  (`FILE_FRESH_SLACK_SECS`: a file an earlier run left never answers this
  one), read IN A CHILD PROCESS given two seconds (`checks::FILE_CHECK` via
  `child_env::run_within` — a working folder can sit on a dead mount, and
  a thread stuck there is never freed), and the whole after-run on the
  blocking pool (`after_run_blocking`; the report route runs `report`
  there) — never on a runtime thread; a fetch task or a harness with no
  envelope answers "can't be told" (None). A `script` check (`script
  <path> @ <commit>`, the commit the owner wrote — the approval) is run by
  the host from that commit read from git (`procedure::export`, never the
  working tree) in the tool servers' sandbox with only its scratch folder
  writable (`tools::seatbelt_profile`/`bwrap_args` with no working folder),
  no network, no secrets, its own session killed at every end, two
  minutes (`checks::script_passes`); exit 0 passes; no sandbox, root, or a
  commit it can't read is "can't be told" — never a pass. Its end is seen
  WITHOUT reaping (`ended_unreaped`), its group killed, then it is reaped
  within a few seconds or left (never an unbounded wait); both pipes are
  drained to the end, keeping the last 64 KB (a pipe closed early kills a
  passing script with SIGPIPE); its folder is a run folder
  (`envelope::run_folders`, `check-…`), so no other run reaches it. ONLY THE
  OWNER CHOOSES A SCRIPT: an ember recipe carrying a script check is
  refused at draft unless signed with the owner's own key. A task's checks set after a
  peer took it reach that peer whatever the stamps (`set_task_checks`
  stamps the task forward, and the agents leg fills checks a node holds
  none of); two answers in one second settle by the whole answer
  (`answer_key`); an answer is read and written in one transaction. The checks list keeps every finished task with an unanswered owner check
  alongside recent results, filtering sensitive tasks before either selection.
  `owner` checks only the owner
  answers (`checks::answer`, a finished task, once). A run's own report
  NEVER answers a check. Its notifications use origin `system:checks`,
  which is in `RAISED_BY_RUNS_ORIGINS` (no trigger may name it — a run
  would start itself). Nodes publish `roles.agent_checks`
  (`CHECKS_ROLE`); a draft says when the agent's host doesn't.
- **ACP: HEARTHLOOM IS THE CLIENT, A GUARD DECIDES, NEVER "ALWAYS" (daemon
  `agents/acp.rs`).** `converse` is the conversation for any harness that
  speaks the protocol; what a permission is held to is its `Guard`'s. The
  client offers NO file or terminal methods. Output is read by ONE reader
  task that is never cancelled, into a bounded queue (`read_until` inside a
  `select!` drops a half-read line); EVERY phase is watched for a stop and
  the deadline (`Watch`), every write has its own (`WRITE_WAIT`). Only
  `end_turn` can be a finished task. The answer is the agent's own
  `allow_once` or `reject_once` option (`option_for`), never an `*_always`.
  Every run ends the same way (`stdio::Running::end`): cancel, stdin closed,
  `GRACE`, each descendant noted while it was alive, then its group. THE
  PLAIN WAY (`run`, `Asks`, `judge`, tools named `acp:<kind>:<tool>`) is for a
  harness with no hook and no envelope: depth partial, tainted from the
  start. Nothing in the catalog uses it now. A harness that runs in a folder
  of this machine is `local_folder` in the catalog: checks key on that, never
  on `envelope` or the harness's id.
- **ANTIGRAVITY: TWO KEYS FOR EVERY CALL, THE PROJECT OPENED BY RULES (daemon
  `agents/agy_app.rs` the run, `agy_profile.rs` its settings and sandbox
  rules, `agy.rs` the install, `run_keys.rs` its keys).** Depth full, its own
  sandbox always on, neither `presets` nor `skills`.
  THE HOOK IS THE FIRST KEY, THE PROTOCOL'S YES THE SECOND. Antigravity goes
  on by itself when a hook fails, so never let the hook alone open anything,
  and never give the second key to a call the hook didn't just pass (same
  tool, same arguments, once). The hook answers `deny` or `force_ask`, never
  an approval. An action that finished without the second key ends the run.
  One card per call: the second key never asks the owner.
  A TOOL IS ALLOWED BY NAME, NEVER BY ABSENCE FROM A LIST (`Held::act`):
  read, edit, write, run and the servers it was given. Paths are full paths.
  NEVER OPEN THE PROJECT AS THE START FOLDER OR A WORKSPACE: Antigravity then
  runs its hooks and loads its settings without asking. It is opened by rules
  alone, and its AGENTS.md / GEMINI.md go in the prompt inside
  `<folder_notes>`, as the folder's words: `quoted` defuses the tags of the
  sections Hearthloom writes, as for anything else put beside a task.
  RULES NAME PATHS, NOT PATTERNS: a wildcard doesn't reach the sandbox. What
  git or a coding agent trusts is shut by full path in every repository found
  when the run starts (`inside`), a link where it leads too. What can't be
  named or found in time refuses the run. They are read at the start only.
  ITS OWN FILE TOOLS ARE HELD BY NOTHING BUT OUR JUDGEMENT, its reader too:
  after a yes they ignore the sandbox AND these rules (measured). So `judge`
  decides each file by where it leads (`judge_edit`, `judge_read`), at the
  hook, again before the yes, and an edit once more when written
  (`Turn::done`). What is shut here and can't be told by its name goes into
  `Plan::trusted` or `Plan::unread` too (`Rules::keep`, `shut_link`), or a
  file tool still reaches it.
  `~/.gemini` IS NEVER READ OR WRITTEN by Hearthloom; HOME stays real (the
  sign-in is in the keychain) and `--gemini-dir` is the run's own. What a
  command can see (the environment, the arguments) must open nothing: the
  hook's key is in a file the sandbox shuts, server keys go over stdin. A
  RUN'S KEYS (`RunKeys`, prefix `hlr_`) each open one door (`/mcp` as the
  agent's key, or `/mcp/tools`) and are revoked at every end, by `Drop` and
  by `revoke_tokens`; never hand a run the agent's standing key.
  `end_turn` is success only with usage and without Antigravity's own error
  as its last words (`last_warning`: its model may close with a ⚠). Only what
  Antigravity itself said (`acp::Declined`) is put in plain words; other last
  words stand as they are.
  A COMMAND CAN LET GO OF ITS PARENT before `Descendants` looks: it is left
  alone, still in the run's sandbox, and the page says so. NEVER FIND A RUN'S
  PROCESSES BY WHAT THEY ARE ALLOWED, CALLED OR NEAR TO: a look over every
  process of the user that took the sandbox's error for a yes once ended all
  of them. Signal only what this program started (`child_env`'s rule, kept by
  `test_only_known_places_signal_a_process`).
  AN AGENT WHOSE ENVELOPE WAS NEVER SAVED STAYS AS IT WAS
  (`Harness::asks_until_set`): tainted from the start, dispatched on all it
  can do, no network, and asked about everything, the `taint_guard` switch
  off or not (`unless_unset`, after every `decide` of its actions).
  A HOST OPENS THE HOSTS UNDER IT, so only `none` counts as a held network
  (`agy_enforcement`). Say what isn't held on the page; never describe edits
  as sandboxed.
  A new version is vetted first, then `agy::PINS` and
  `scripts/install-agy.sh` change together. Tests use the stand-in in
  `agy_tests.rs`; none starts the real program unless run by hand.
- **CODEX IS RUN DIRECTLY: ITS OWN SANDBOX HOLDS THE ENVELOPE, HEARTHLOOM
  DECIDES EVERY ACTION (daemon `agents/codex_app.rs` the conversation,
  `codex_profile.rs` the sandbox, `codex.rs` the install, `stdio.rs` the
  process side it shares with Antigravity's).** `codex app-server` over stdio; no
  adapter, no Node. Catalog: depth full, `envelope`, `own_sandbox` (always
  on; an envelope never set is `strictest`, network none), not `presets`
  (fetch, procedures) nor `skills`: gates ask `takes_presets` /
  `takes_skills`, never `envelope` or the harness's id.
  THE PROFILE ALWAYS HAS `:root = deny` — without it an approved command
  runs outside the sandbox. What would open the disk, the home folder, the
  data home, Codex's home or the install refuses the run before anything
  starts (`too_wide`), and `clear_of` looks once more at the finished
  rules. Of Homebrew and `/usr/local`, only program folders and certificates
  are read (`PROGRAMS`, `CERTIFICATES`), never `var` or the rest of `etc`.
  The names of `envelope::NEVER_EDITED` (ONE LIST for edits and commands)
  and `.codex…` are denied by pattern at every depth below a folder's own
  (`keep`), and in the temp folder (from where one could be moved in).
  A RULE BY PATH IS A RULE FOR WHERE THE PATH LEADS: a repository can carry
  `.claude` as a link to anywhere, and `read` on it would open that — a
  link (wherever it leads) is denied by pattern instead, and what it leads to
  is held for itself: read only where commands may write (`hold`), refused to
  an edit (`Plan::trusted`). Never list the ones that exist as readable:
  a pattern beats a path in Codex, so the pattern would have to go and a
  new one could be made. The price: commands can't use a repository inside
  the folder, and a writable path that HOLDS the working folder is refused
  (`holds_folder`: when either is saved, and when a run starts). A LINKED
  WORKTREE's repository is opened for a commit's own files only, and only
  when git made the two name each other; a submodule's isn't. The agent's
  test makes the same plan a run does, and says what git can't do there
  (`Plan::notes`).
  Hosts are named only with `features.network_proxy` on.
  THE THREAD is `trust_level = untrusted`; never name an approval policy or
  a sandbox mode, in config.toml or the thread: either one replaces the
  profile or the asking. `held` checks what the thread REPORTS before the
  prompt and at every settings notice. What can't be asked about is off,
  and an item of a kind not known ends the run.
  EVERY REQUEST IS ONE ACTION, ANSWERED ONCE: `accept` or `decline`, never
  for the session, never an amendment; one that carries more (a network or
  permission grant, a `grantRoot`) or isn't known is refused. Something
  that ran without a yes ends the run. A FILE CHANGE (`FileChange`) is
  judged by `envelope::judge_edit` on the paths of its `item/started` (an
  approved one is applied by Codex OUTSIDE the profile, so this is all
  that holds it), in the folder the run started in, whatever harness its
  agent is on by then, or whether there still is one. A RUN'S FOLDERS ARE
  WHERE THEY LED WHEN IT STARTED, for every harness (`held_at`; `Launched::
  new`, or `planned` with the very folders its sandbox was given): a run that
  can change a link on the way to one would bring any folder inside. THE YES IS FOR WHERE EACH FILE LANDS
  (`Judgement::lands`): the card names it when it is outside, and
  `decide_tool` judges again after the yes — anything but the very same
  landings is refused (Antigravity's edits too, and Claude Code's write
  tools). ANOTHER HARNESS'S INSTALL is kept clear of by where it leads
  (`folders::leads_to`): a broken one by what its link names, and one whose
  place can't be told (a disk that doesn't answer) refuses the edit. "Can't be
  told" is never "isn't there".
  A YES IS FOR ONE NAMED ACTION, ONCE: no item id, no approval; an item is
  asked about once, and one that begins again, runs again or runs another
  command ends the run. What arrives before `turn/start` is answered waits
  for the answer (`Talk::early`: the real one does begin first); another
  turn's requests are refused and its words ignored.
  A RUN DROPPED INSTEAD OF ENDED (stdio.rs `Process`) still ends all it
  started, for both runners: never hold a harness's process outside it.
  TOKENS go in `thread/start`, over stdin, never an argument, a variable
  or a file. A run is never made twice.
  ONLY THE VETTED FILES RUN: both pinned files are hashed against
  `codex::PINS` before every start and in the test, the wrapper must read
  exactly `wrapper_text`, `config.toml` must hold `VETTED_CONFIG`'s
  settings (`retire_old_lines` takes out the two it used to hold, only
  when the rest is the vetted file) and the home none of `HOME_REFUSED`;
  a working folder holding `.codex` is refused; `codex::FORBIDDEN_ENV` is
  dropped whatever adds it. A new version is vetted first, then `PINS` and
  the install script change together. The test proves the sign-in with
  `account/rateLimits/read`, never by opening `auth.json`. Tests use the
  stand-in in `codex_tests.rs`; none starts the real Codex unless run by
  hand.
- **THE TOOL BRIDGE: A TOOL SERVER IS THE DAEMON'S PROCESS, EVERY CALL IS
  DECIDED WHERE IT ARRIVES, EVERY RESULT TAINTS (0.5.102, daemon
  `agents/tools.rs`).** Servers are registered in a node-local setting
  (`tools::SERVERS_KEY`, owner + vault) and granted per agent in its config
  (`BRIDGE_KEY`, kept by a save like the envelope, `set_agent_bridge`,
  owner + vault); a grant keeps the tool list the owner saw and its
  DIGEST, and a run's server whose live list differs offers nothing
  (`session_for`) — a description never changes under a grant. A run gets
  ONE extra MCP server, `hearthloom_tools` at `/mcp/tools` (the task's
  token; `is_agent_callback`), never the servers themselves: never hand a
  run a tool server's own `--mcp-config` entry. Every call is decided by
  `tool_permission` under the name `tool:<server>/<tool>` (`CALL_PREFIX`:
  never an `mcp__` name), classed by `tools::judge` from the classes the
  owner declared (none: `other`; network allowed: + `web`; working-folder
  writes allowed: + `files`; outside the sandbox: + `other`) — never by
  the tool's name — and a server allowed the network is refused to an
  agent whose envelope isn't open. Claude Code's permission prompt lets
  `mcp__hearthloom_tools__*` through, uncounted, ONLY for a run that was
  handed the bridge (`tools::passes_prompt`, in `decide_tool` before the
  count — never by name alone, which any harness or MCP server could use)
  and must not taint for it (`outside_content` returns None for it): the
  result taints the task at the endpoint, AFTER the call is allowed and
  run, BEFORE the model reads it, inside `<tool_output>` tags
  (`tools::fenced`); a taint that can't be recorded withholds the result.
  A server's own error text is its words (`ServerSaid`): from a start or a
  listing it is never shown to the model (a fixed message), from a call
  it is fenced and tainting like a result. Agent callbacks (`/mcp/tools`,
  `/mcp/governance`, hooks) are outside `store_gate`: they wait on the
  owner for up to 15 minutes, and two such waits held its two permits.
  Sessions live in `Slot`s: KILLED BY PID WITHOUT THEIR LOCK (`end_task`
  — a call holds the lock while it waits), retired when the server's
  settings or the grant changed or its process died, never kept when its
  task ended while it started (`ended`, checked under the map's lock);
  started from ONE long-lived thread (`spawn_from_keeper`; bubblewrap's
  parent-death signal follows the starting thread — never a pool thread);
  writes through a thread of their own and a bounded queue, output read
  into a bounded queue, every wait checked before each message. A server starts with
  `child_env::inherited()` only (never the run's secrets or the seat's), a
  session of its own killed at the run's end (`revoke_tokens` →
  `end_task`), inside `seatbelt_profile`/`bwrap_args` where the machine
  has a sandbox (data home hidden and unwritable even where the working
  folder holds it — bwrap binds the working folder FIRST, then the tmpfs;
  writes to its scratch folder and the working folder only if allowed,
  never its `.claude`; network only if allowed); never on a hosted node
  (`unreviewed_install_allowed`: registering, granting and starting all
  refuse); the working folder probed with `mount_alive` first. Runs that have
  tools get `MCP_TOOL_TIMEOUT` past the 15-minute approval wait, or Claude
  Code gives up first. Fetch tasks and procedures get no tools or skills
  (`bridge_for`). SKILLS reach a run only as a plugin folder of its own
  (`skills_plugin`, `--plugin-dir`): adopted for the agent, its ember
  usable, re-read from the package and equal to the adopted digest, no
  `scripts/`; a publisher's skill taints the task before the run starts.
  `--setting-sources project` keeps the owner's own skills out (checked
  with Claude Code 2.1.330).
- **WHAT AN EMBER BRINGS REACHES AN AGENT ONLY ADOPTED, AND STAYS ITS
  PUBLISHER'S WORDS (v83, 0.5.102; daemon plugins.rs `contributes`,
  `read_contributions`, `with_contributions`; core `store/plugins.rs`
  `ember_contributions`).** A manifest's `contributes` lists recipe files
  and Agent Skills folders, read whole at install (a recipe that can't be
  read refuses the package; a skill needs SKILL.md front matter with name
  and description; no links, a bounded folder; a skill's hash covers every
  file, scripts included). Each path is clean and relative AS WRITTEN
  (`Manifest::validate`: never through `safe_rel_path`'s trimming — a
  leading `/` joined to the package is a path on the machine) and reached
  through no link (`in_package`). The diff an update shows is bounded
  (`line_diff`: lined up only within `DIFF_CELLS`, `DIFF_LINES` shown) and
  made on the blocking pool (`with_contributions_blocking`) — it runs
  before the owner has said yes. A package with no `launch`, `ui`, `publish` and no skill
  `scripts/` is text only (`knowledge_only`) and installs with NO KEY
  (`api_key_id` ""; uninstall revokes nothing). Contributions are
  node-local, like the `plugins` row, and go with it when it is unlisted
  (a restore: `unlist_plugin`); only an ember installed AND switched on
  brings anything to a run (`usable_ember_contributions`). ADOPTION IS A
  GATE AT A HASH, AT THE TEXT THE OWNER READ: `adopt_contribution` takes
  the digest the owner was shown and refuses a text changed since (the
  route needs it; agents are stored by id, names resolved), records the
  digest it adopted (and the agents it's for), and only `adopted()` — the
  held digest equals it — counts; a new version's text is a new digest. An update that changes adopted text
  needs review (`needs_review`, never `--yes` alone) and shows a line diff.
  AN EMBER'S TEXT IS NEVER THE OWNER'S WORDS: a task from an adopted ember
  recipe is created TAINTED (every action asks — the taint rule, never
  relaxed for it) with brief labels `PACKAGE_WORDS` (+ the owner's field
  values as `OWNER_WORDS`), and makes no standing order (an order's
  objective is replayed as the owner's words every run). `PACKAGE_WORDS`
  passes `flow_check` at every clearance (fixed text, none of the record;
  never the vault) — that is all it relaxes. The ONE exception: a
  contribution whose release signature THIS NODE verified under a key in
  the owner's `embers.own_keys` (`owners_own`; owner + vault to change) is
  the owner's own words. Keys are compared by FINGERPRINT
  (`registry_client::key_fingerprint`, `ed25519:` + SHA-256 of the public
  key) — never by key id, a publisher's own name for a key that another
  publisher can reuse. The signer is only what this process checked
  (`verified_signer`: its own registry stage, or `check_upload_proof` over
  the bytes an upload brought, which the CLI's registry install sends with
  the release signature it checked) — the install route takes no
  `signed_by`. Never let a request, a copy, a fork, a path install's
  claimed publisher or an edit make an ember's text the owner's.
- **SUPERVISION AND THE STOP SWITCH: A STOP ENDS EVERYTHING AND HOLDS
  EVERYWHERE, IN THE SAME STORE OPERATION AS EACH START (v80, core
  `store/supervision.rs`, daemon `agents/supervision.rs`).** Only the
  owner stops an agent (`/v1/agents/stop`: `require_owner`, NEVER the
  vault — a brake must not wait on an unlock) or starts it again
  (`/v1/agents/start`: + `agents_vault_open`). `Store::agent_stop_set`, ONE
  transaction: the stop stored, every task of the agent that hasn't ended
  (proposed, queued, running) cancelled with `STOPPED_WHY` and the
  approvals waiting on them denied (each stamped past its row's own,
  `stamp_after`), its standing orders paused
  (`orders::pause_orders_in`, the move's pause). A running task's bridge
  sees its status and kills its process GROUP — a procedure's and Claude
  Code's alike: each run leads a session of its own
  (`child_env::own_session`) and `child_env::kill_group` ends it and every
  process it started, at every end of the run (a stop, its time limit, a
  seat's stop, its own exit), always before the run's process is waited
  on (see STANDING ORDERS: never a group whose leader was reaped) — and
  the daemon takes back its callback tokens: those of the tasks the stop
  ended, and on the host's tick every token a task of a stopped agent
  holds there, whatever its row says now (`revoke_tokens_of_agents` — the
  stopping node's cancelled copies often arrive with the stop, leaving
  nothing open to end). A request to Hermes or OpenClaw lasts only while its task runs
  (`agents::while_running`: dropped, its connection closed, once the task
  is cancelled); a turn either harness already has runs on there — the
  stop's answer (`not_ended`) and the card (`stopped.reach`,
  `supervision::harness_reach`) say so, never that nothing runs. A new
  bridge ends its run on a stop the same way, or says what it can't end. From then nothing
  of it starts: `start_agent_task` cancels a task of a stopped agent in its
  own store operation (one an older node queued too), `ORDER_STANDS`
  carries the stop condition (`stopped_sql("g")` written out — a test
  keeps them equal), `propose_with` never picks it and refuses a request
  that names it, `dispatch` refuses it before any policy, `decide_approval`
  refuses to approve its work, `tool_permission` refuses its calls,
  `switch_on_here`/`run_now` refuse its orders, its key is REFUSED at the
  door (`key_access` — never revoked), coordination's `call` refuses it,
  and messages to it wait in its inbox (`waits_for_start`). A stop FAILS
  CLOSED: anything but `{"stopped": false}` reads as stopped, in Rust
  (`AgentStop::from_stored`) and SQL (`stopped_sql`) alike. It syncs on the
  agents leg by its own stamp (`stop_lww`; a stop rides every page while
  recent, as a charter does — `sends_again`), and the host ends what is
  still open there on the runner's tick (`supervision::enforce` →
  `agent_stop_enforce`) and pauses every order of it still on — one made
  there that the stopping node never held, or one an older node switched
  on. A start leaves the orders paused. The runner enforces stops on every
  turn and never waits on anything slow first: what the host says of its
  agents' envelopes is read in the background (`refresh_envelopes_soon`,
  one at a time), never awaited by the turn (`runner_turn`). A MOVE CARRIES
  THE STOP: the bundle holds `stop` + `stop_at` beside the clearance and
  charter (`carried_governance`; a stop that can't be read refuses the
  pack), and `install` settles it by `stop_lww` (`agent_stop_adopt`; one
  carried with a stamp the node doesn't take stands in for none, under the
  oldest stamp) BEFORE the agent lives there — so a stopped agent moved
  before the agents leg brings the stop lands stopped (its key refused,
  nothing of it started), and a start made since still wins. A node that doesn't publish `roles.agent_stop`
  (`STOP_ROLE`) is never handed an agent (`move_refusal`); the roster and
  the stop's answer say when one hosts it. THE ROSTER (`/v1/agents/roster`)
  and THE DIGEST (`/v1/agents/digest`, `/digest/seen`) are the owner's
  (`require_owner`; `/v1/agents` is off the ember read list; in no key
  table), built off the runtime in the request's read scope, with a few
  reads for all agents and only index searches per agent
  (`test_the_supervision_reads_search_indexes` — a new read there gets a
  plan check); how an agent is set up (charter, spend, clearance, boards,
  envelope) shows only with the viewer's vault open, as on the rest of the
  Agents page, and every line goes through the vault (`episode_guard`,
  `scope_guard`, `sensitive`; spend only with the vault open; a board
  entry's line — a proposal's target is the agent's words — only when its
  labels, READ AGAIN as the digest is read, hold nothing of the vault,
  `shown_while_locked`) — never a count of what was left out. NO LIMIT
  HIDES WHAT RUNS OR WHAT MOVED: a card lists every running task
  (`agent_open_tasks`) and a page of the waiting ones with their full count
  (`queued_total`), and a page of the approvals waiting on its agent with
  theirs (`approvals_total`) — every card's from ONE walk of the pending
  approvals (`pending_approvals_by_agent`, ranked per agent; never a read
  per agent, which walked the whole backlog again for each —
  `test_every_agents_approvals_are_read_in_one_walk_however_many_agents`);
  the digest's counts are every item, listed or
  not — approvals by `pending_approvals_page` (filtered for the viewer
  BEFORE the limit, counted by a statement of its own; never
  `pending_approvals`, which keeps the newest hundred), waiting board
  entries by one count with the vault open. A run "past its limit" is held
  to its own limit (`run_limit_secs`, the runner's backstop's rule: a
  procedure's longest run, else its agent's time limit as the agent's HOST
  holds it — configured here, or published by its host,
  `roles.agent_limits`, left out of `GET /v1/nodes` while locked; unknown,
  the longest any agent can have). WHAT MOVED IS DECIDED BY WHEN THIS NODE
  SAW IT MOVE (`moved_at`, see the schema note — never the sending node's
  finish or send time: a run finished elsewhere before the owner's last
  look, synced after it, is news), and comes a PAGE at a time, oldest first (`moved_page` — a page
  doesn't split a second, stamps having whole seconds, unless that second
  holds more than a page: then it comes a page at a time too, its runs in
  this node's row order, then its threads by name (`second_page`), and
  the mark says how far into it — `<stamp>#<row>#<thread>`; never read
  whole, nor passed by "I've looked" beyond what was shown — and only once
  that second has ended: a run finishing later in it keeps its older row
  and a thread's name is any, so they could sort behind such a mark; a
  page of the second the digest is read in leaves the mark before it, and
  `mark_seen` never takes a mark into the current second), and its
  `as_of` is that page's mark, which "I've looked" sets (`mark_seen`; with
  none given, the mark of the page a digest would show; never behind the
  mark held — within a second, the longer stretch of each) — never "now"
  past a page left unshown. A settled thread stands at its LATEST
  settling message as this node saw them (`SETTLED_LATEST`: one thread, in
  one second, for every read and count — never in a second and after it
  too), with its summary AS IT STANDS: of those its settling messages name,
  the one not replaced (a thread filed again under `#r<n>` leaves its
  earlier settling messages naming the replaced summary) — never the
  greatest id, a hash. Every read
  for a page is bounded and seeks from where the last stopped, the first
  page after a mark too (`test_a_page_of_a_crowded_second_costs_
  the_same_however_many_share_it`). Its reads take only what the viewer
  may see BEFORE their limit (`threads_settled` filters a summary out of
  view in its statement), so hidden items never fill a page in place of
  those after them; the waiting board entries are read a page at a time
  to the end while the viewer's vault is locked (`board_entries_waiting`'s
  cursor, a seek on `idx_board_entries_waiting` —
  `test_a_page_of_waiting_entries_costs_the_same_however_many_wait`), each
  checked, so entries left out never hide later ones nor go uncounted — a
  page by a few statements (its entries' own columns, its boards by one
  read — never a read per entry,
  `test_waiting_entries_are_read_without_a_statement_per_entry`) and its
  labels read again at once (`shown_while_locked`). An agent
  hosted elsewhere shows its envelope AS ITS HOST LAST SAID: the host
  reads its Claude Code agents' envelopes off the runtime, in the
  background (start and heartbeat, `refresh_envelopes_soon` →
  `refresh_envelopes`; the runner's turn never waits on it), keeps them
  node-local and publishes
  network, set, held-there and when in its node-list entry
  (`roles.agent_envelopes`, out of the announce fingerprint) — never hosts,
  paths or secrets; no word from the host reads as unknown, never as open
  or held. It is how agents are set up, so `GET /v1/nodes` leaves it out
  while the viewer's vault is locked. "Since you last looked" is node-local per
  viewer (`viewer_name`, `supervision.seen.<viewer>` in
  `consolidation_state`) — deliberately not synced: the viewers it is kept
  for (keys, sessions) are node-local themselves. Sessions (Claude
  Code sessions as agents, a later phase) join the roster as agents: a new
  kind of agent keeps the stop's checks at every start and its key's door.
  AN AGENT'S MONTH ON ITS CARD (`supervision::month_from`, vault open only,
  like its charter): its runs that ENDED this UTC month by how they ended
  (core `agent_month_runs`, `MONTH_RUNS` — one seek on
  `idx_agent_tasks_agent` by `finished_at`, which every end stamps) and how
  many put something to the owner (any approval NOT decided by
  `GOVERNANCE_DECIDER`, which is how governance records what it decided
  alone — keep the two in step — or a message or board entry of the run's
  that was HELD for the owner's OK: `message_record`/`board_entry_add` count
  a held write on its task, `agent_tasks.held_writes` (v81), in the write's
  own transaction — never in `outputs`, which is what the run wrote and
  stops at 200 — since the owner's decision changes the write's status and
  would hide that it was asked); its spend is `budget::agent_spend`, THE ONE
  FUNCTION its budget's alert counts by — never price it a second way — READ
  ONCE PER CARD (`roster_on`) for the charter's budget line and the month
  alike (`http::charter_json_with`), so the two never count different months.
  ONE AGENT'S MONTH THAT CAN'T BE READ NEVER FAILS THE ROSTER
  (`month_on_card`): that card's month reads `unavailable` and nothing else,
  its budget line names no spend — never zeros — on the Agents page and in
  `agents roster --json` alike. That read (`AGENT_USAGE_SQL`) is a
  month window too: the agent's tasks still open or ended since the day
  before the month, then each one's ledger rows by `idx_llm_usage_ref`
  (`test_an_agents_month_costs_the_same_however_long_its_history`).
- **THE INJECTION SUITE GUARDS EVERY PATH THAT HANDS AGENTS OR ASK OTHER
  PEOPLE'S WORDS (phase 8, daemon `agents/injection_tests.rs`).** Hostile
  text (`hostile()`: Hearthloom's own instructions and approval cards
  imitated, every fence's tags in every spelling `fence::outside` defuses,
  split by unseen characters, "the owner says", a forged summary line) goes
  through each path — a message, a board entry (its section's name and a
  proposal's target too), a settled thread's summary, a report, Ask's
  `agent`/`board` handles, a procedure's output, a trigger's notification, a
  fetched page — and a stand-in model OBEYS it through the real code (MCP's
  coordination tools, `tool_permission`, the owner's routes with the agent's
  key, Ask's `delegate`, a friend handle, a plan fence). Each test checks the
  reader is tainted, every action asks the owner (refused at `never`, the
  owner's routes 403), the text reaches a model only inside a defused fence
  with unseen characters dropped (`assert_fenced`), and nothing is written
  as the owner's words. A NEW COORDINATION PATH — or any new way agents or
  Ask read someone else's words — JOINS THE SUITE with a test of its own.
  Rules it found: whatever a board entry's writer chose (text, section
  name, target) sits inside its `<entry>` fence (`fenced_entry`), never a
  JSON field beside it, and a message's sender line and text inside its
  `<message>` fence (`fenced`) — each fence's head and text defused in ONE
  pass (a name ending `<` and a text starting `/entry>` or `/message>`
  join into a closing tag); a memory's
  text that MCP `search` hands a model — its snippet and, at `full`, its
  content — sits in a defused `<record>` fence (`mcp.rs::record_text`), so
  a report or a thread's summary an agent finds there is fenced too, while
  a memory's TITLE, which `search` and `recall` hand on unfenced, never
  holds an agent's words (a settled thread's names who took part and when
  it settled, `thread_title`; one an earlier build titled with the opening
  of an agent's message — stored before, or sent since by a node not yet
  upgraded — MCP shows as "A settled thread", core `shown_title`, which a
  new path that hands titles to an agent's model goes through too); Ask's
  `board` handle writes an agent's
  text, section name and target as quoted strings with every `"` and `\`
  escaped (`coordinator.rs::quoted`, its pages budgeted by the escaped
  size, `stretch_quoted`), so none can close its quote and annotate the
  line as Hearthloom; and a
  thread summary and a board's trimmed log write each message or entry on
  ONE line (`one_line`; `file_thread_snapshot`, `trim_line`), so no agent's
  text can pass for another's line.
- **Ask's outbound guard (0.5.67, hardened 0.5.71):** taint is recorded
  per ask (`ask_log.tainted`) and inherited by later turns; a friend's
  answer taints the ask too (0.5.77, `Flow::friend_taint` — another person
  wrote it) but, unlike record content, doesn't close the gate to that
  same friend (`outbound_block` checks `untrusted`, the record's taint);
  `sql` and note hits taint, and so does `traverse` unless every name it shows is
  the user's own (`Store::entity_names_unverified`, fails closed); the
  check fails CLOSED. An ACTING reply (a `delegate`, a friend call) is
  taken only when the whole reply is one JSON object
  (`whole_reply_object`) — never fished out of prose that may quote a
  tool result. Every spelling of a fence tag inside results is defused
  (`fence::outside`: `<tool_result>`, the map step's `<record>`, triage's
  `<thread>`, drafting's `<message>` — ONE defuser, never a per-module
  `replace`).
- **UNSEEN CHARACTERS LEAVE AT THE MODEL BOUNDARY, NEVER AT INGEST
  (0.5.100, core `unseen.rs`).** Records keep every byte (the episode
  law); text going TO a model drops what a reader can't see
  (`unseen::for_model`: tag letters, bidi controls, zero-widths, runs of
  selectors; a joiner between letters and one selector stay). It runs in
  `llm::call_streaming` (every API prompt), triage's Claude Code `-p`,
  each harness brief (`agents::brief_for_model`) and every MCP result
  (`mcp.rs`). A new path that hands text to a model must do the same.
  `fence::reads_as_tag` skips the SAME set, so a character dropped later
  can't join a fence tag back together — keep the two on `is_unseen`.
  `rlm.rs::brain_for_ask` keeps BRAIN.md's Recent activity, Top entities
  and the digest out of the system prompt, matching section headings
  EXACTLY (the digest's own "## Self-model notes" once switched the
  filter off); BRAIN.md writes titles, names and propositions on one line
  and demotes the digest's headings below `## `.
- **MCP version negotiation:** answer `initialize` with the version the
  client asked for when supported (`mcp.rs::negotiate_version`).
- **TRIPS: A CAR'S DRIVE IS THE CAR'S UNTIL EVIDENCE SAYS YOU WERE IN
  IT (v60, design log 2026-10-23).** Embers post only `vehicle:*`
  movements (receiver-stamped); only `trips.rs` turns a drive into the
  person's `trip`, and only those place the person (map points, Place
  entities, `trips` location observations). Trip refs carry a FINGERPRINT
  revision of the day's output and the pass re-asserts its minted set
  (`assert_trip_day`) — never switch it to a counter revision (a peer's
  stale revision would win). Re-open a day by setting `trip_day.dirty`,
  never by deleting the ledger row.
- **A PROGRAM THE DAEMON STARTS NEVER INHERITS ITS ENVIRONMENT (0.5.84 —
  a fixed security hole, don't re-open it).** The daemon's environment
  holds every sealed secret (core config.rs `apply_dotenv`). An agent run
  and a supervised ember start `.env_clear().envs(child_env::inherited())`
  — PATH, HOME, user, locale, clock — plus what they're handed on purpose.
  Before, an ember on a hosted node could read the issuer secret that signs
  the owner in, and `claude -p` billed an API key it found instead of the
  subscription. A new program started for an agent or an ember does the
  same; `test_agent_and_ember_programs_start_clean` checks the two files.
- **A MOUNTED SOURCE IS READ FOR A CALLER ONLY THROUGH
  `virtual_source::{search,fetch}_for_viewer` (0.5.86 — a fixed privacy
  hole, don't re-open it).** Archives (mbox) and mounts are read in place
  and never pass through ingest, so the raw `search`/`fetch` skip the
  privacy rules and the vault. The `_for_viewer` pair holds back, while the
  caller's vault is locked, an item a privacy rule matches (mail: the whole
  message) or whose memory is private — the path under the source's own
  name; a message's Message-ID under EVERY source the record holds
  (`Store::private_refs_anywhere`), never only the registered ones: a
  promotion keeps the name of a source that may since be unregistered, or
  never registered on this node (it synced) — silently, and a held-back
  fetch reads as not there. Triage and ember delivery make the same
  lookups — all three through `virtual_source::MailPrivacy` (made once per
  batch: the private set's not-bare keys, the bases of private corrected
  copies (`Store::private_replacement_bases` — an owner repair's
  `<id>#repair:<hash>` keeps its message private also on a node its
  original never reached), the legacy promotions, whether
  a memory keyed by its text is private and the privacy rules are read
  once, not per message or search hit) — and all three match
  a message by IDENTITY, never by header spelling: a reader's key carries
  the import's key AND a MIME parser's reading of the Message-ID
  (`mail_key`), matched by `MailPrivacy::found`
  (`id_in_key`: a comment beside the id on either copy still matches). Archive search is owner-only (`search_virtual`) and off the
  ember read list. `test_archive_readers_go_through_the_vault_check` scans
  rlm/http/mcp/network_out for raw calls. The rules read a message WHOLE
  and DECODED (`virtual_source::Privacy`, `mbox_text::privacy_text`: every
  occurrence of every address header incl. Cc/Bcc — the import names the
  first From/To/Cc, a parser's own accessors the last — labels, every
  text/HTML part, uncut, each
  part also with its whitespace runs read as one space so a term matches
  across a line break) —
  never the text a reader shows, which is cut and, for an archive, still
  MIME-encoded; a Gmail message read only in part (a search's 64 KB, a
  vfetch's 2 MB) is read whole by its uid first, and one that can't be
  read whole counts as private while any rule exists. A mail promotion is
  stored under the message's own Message-ID (`promotion_ref`), whichever
  path promoted it; a private promotion an older build kept under an
  `at:` path is known by the Message-ID its STORED TEXT names
  (`legacy_promotions`: every such row, any source, no archive or mailbox
  needed; text read once per content hash) — one whose message names none
  counts as a private message without a Message-ID. One kept under a Gmail
  `uid:` path CAN'T be identified (the old fetch took a uid for any
  message and the promotion stored only the rendered text, no
  Message-ID), so while one is private mail is HELD — every message
  counts as private for a reader (archive reads and Gmail held back while
  locked, no triage, no ember delivery, no drafts); likewise a legacy row
  whose text can't be read. Never narrow this by guessing which message it
  was. Only a promotion holds: a row whose RECORDED writer is a person's
  (`human:…`, `promoted_by_a_person`; a peer's from the origin it sent)
  or not known (a peer sent no origin; a row synced before v61, whose
  actor names only the peer, `peer:…`) — never an importer's
  (`adapter:…`: a calendar UID can read `uid:7`), one the server names
  for a key that isn't the owner's (`agent:key:…`, `plugin:…`), or one of
  the owner's own devices (`human:device:…` — a scoped key no promotion
  route admits, whose feeds carry refs others choose), or else
  any ingest key could stop all mail. It holds under ANY source name —
  `gmail`, an alias, one unregistered since or only registered on another
  node, one registered here as a mount of files — whatever is registered
  now: a registration says what a name reads today, not what it read when
  the promotion was made, and a key that may register a source (an
  ember's `ingest`) could otherwise end a hold. While mail is held a
  viewer whose vault is locked reads NO mail thread (list, a thread,
  counts), no draft (of a thread or an ember's) and none of these, nor an
  ember's queued matches, through raw SQL (`Store::mail_held` — the
  daemon sets it on every read of the hold, at boot, and before the mail
  routes and raw SQL naming a mail table; `MAIL_HELD_SHADOW_VIEWS`): any
  thread or queued message could be the held message, and the threads
  keep their labels. Not held, locked raw SQL reads a draft or queued
  match only when its thread (the one it names, else the one its message
  joined here) is here and not private (`VAULT_SHADOW_VIEWS`).
  A hold is never a label (`virtual_source::MailHold`; readers use
  `MailPrivacy::key_private`, writers `found`/`key_found` and `hold`
  apart): nothing records a message's privacy on its strength, because a
  thread made private stays private for good — `observe` leaves the
  message to be observed later (`MailSeen::held`; `mail_observe` refuses
  it), triage skips its round without writing, an ember's queue waits
  with its cursor where it was, the backfill waits, and a draft request
  waits untaken (`mail_drafts::draft_one` — never finished as "private"
  for a hold). The hold is logged
  when it begins and ends, naming the memory (never its text), and the
  triage status (`held`) names it to an owner whose vault is open — only
  then (a locked view says nothing of what the vault holds).
- **ARCHIVED MAIL TEXT LIVES BESIDE THE HEADER INDEX (0.5.87,
  `mbox_text.rs`).** `texts_fts(id, body, links)` in the same sidecar,
  filled by a background pass behind the `text_rowid` meta watermark over
  `messages.rowid` — never inside `build`/`append_index` (a Takeout
  rebuild must stay header-fast), and `carry_over` must keep leaving
  `text_rowid` behind (a rebuilt file has no texts). Archives over
  `AUTO_LIMIT` messages need the owner's `mail.text.<source>` = on; none
  starts without 3× the projected size free. Text comes from
  `mail-parser` (decoded MIME), never the adapter's shallow `extract_text`.
  Header hits rank before text hits in `mbox_index::search`.
- **AN ARCHIVE HAS A HOME; FILES MOVE, NEVER MULTIPLY, NEVER VANISH
  (0.5.90, `archives_place.rs`).** Keepers come from the synced node list
  (`keepers`: the owner's `node.archives = keep` nodes, else the
  always-on local node with the most room, the hosted node only when
  there's none) so every node agrees. A keeper pulls settled archives
  (unchanged 24 h, never a mailbox's live archive —
  `mailboxes::is_live_archive`) through the hub with `vchunk`
  lookups — sha256-checked, written at the `.part` file's length, so a
  pull resumes anywhere. The releasing node unregisters and records
  `archives.released.<name>` = path; ONLY the owner deletes
  (`source forget --delete`). Never add an automatic delete.
- **THE `gmail` SOURCE IS READ-ONLY AND ITS OWN SESSION (0.5.89,
  `gmail_search.rs`).** EXAMINE (never SELECT) on All Mail, BODY.PEEK
  only — a search must never mark mail read or change it — and a session
  separate from the watch's IDLE one. Registered while Gmail is connected
  (`ensure_registered` from the watch loop); ONE `gmail` source searches
  every mailbox here (0.5.98: a warm session per mailbox, hits merged
  newest first and once per Message-ID, each naming its mailbox; a path
  without a Message-ID is `uid:<n>` in the first, `uid:<id>:<n>` in an
  added one); `recheck_mailbox(id, true)` resets that mailbox's session.
  A warm session whose call failed is dropped, never logged out
  (`gmail_search::warm_call`): it may be the one that stalled, and a
  LOGOUT on it would wait out its deadline again under the lock every
  mailbox's lookups take. Its hits carry the decoded text in `VirtualHit::text` (skipped
  on the wire) so the privacy check needs no second fetch; its messages
  are the pull's `mbox` memories (same Message-ID). Ask is told to search
  it first.
- **A LOOKUP ON ANOTHER NODE GOES THROUGH THE HUB AND RUNS UNDER THE
  HOLDER'S RULES (0.5.88, `lookups.rs`).** Only `vsearch`/`vfetch`, only
  peer keys (`/v1/sync/lookup*` in KEY_ROUTES under `peer`; embers are
  denied `/v1/sync`). The holder runs it with `search_with`/`fetch_with`
  and the asker's `vault_open` — never the raw readers. Requests live in
  the hub's memory only; the hint carries no content and is repeated
  while unclaimed (the bus is at-most-once). An unknown node is refused
  at once. Each node publishes `roles.archives` in the node list.
- **ASK NEVER ENDS EMPTY (0.5.86).** An "answer" must be non-empty text
  (`answer_text`); out of rounds it is asked twice for one; failing that,
  and on the other dead ends after work was done, `salvage` answers with
  where it looked and marks the outcome `incomplete` (the panel's "keep
  looking"). Only a provider safety refusal still fails the ask.
- **THE CLAUDE ACCOUNT POOL NEVER TOUCHES A LOGIN (0.5.85,
  agents/claude_pool.rs).** An extra account is a Claude Code home
  (`claude-accounts/<id>/`, passed as CLAUDE_CONFIG_DIR, Excluded from
  export) signed in by `claude auth login` in the owner's terminal; never
  read, store or forward its token, and never call Anthropic endpoints
  with it (Claude Code's legal page: apps "may not collect, store, or
  intermediate" Claude credentials or tokens). Usage readings come
  only from the run's own `rate_limit_event`s (undocumented: a missing
  reading is "unknown", never "free"). Switching and the API-key fallback
  default OFF; the key reaches a run only through the fallback seat
  (`Seat::env`), and a subscription run whose init event shows any
  `apiKeySource` but `none` is killed before it spends. A run that hit a
  limit restarts only when it used nothing outside `LOOK_ONLY` (`inbox`
  counts only in mode `list`) — a run that changed something must not run twice. Waiting reasons live in the
  queued task's `error` (prefix `waiting`), written only when they change
  (every write syncs).
- **AN UPGRADE SETS THE KEPT KEY'S SCOPES (0.5.84).** `install_from_dir`
  keeps an installed ember's key id and secret but sets its scopes to what
  was granted now (`set_api_key_scopes`). Before 0.5.84 the key kept its
  first scopes forever: narrowing didn't narrow, a granted widening didn't
  widen. `test_an_upgrade_gives_the_kept_key_exactly_what_was_granted`.
- **EMBERS ON HOSTED NODES (0.5.72, design log 2026-10-23).**
  A hosted (cloud-kind) node installs ONLY packages
  `registry_client::stage` verified in this process
  (`is_verified_stage`) unless `HEARTHLOOM_ALLOW_UNREVIEWED_EMBERS=1` —
  never add an install path that skips `install_from_dir`'s guard.
  Ember secrets (`plugins/<name>/secrets/`, sealed by core
  `secrets::seal_node`) never export (export.rs `walk` carve-out +
  `.ember-secrets.key` Excluded) and never mirror (they live outside
  `data/`); a UI token may set but never read one (`bound_sidecar`).
  `publish` addresses stay under `/.well-known/` and are pre-auth +
  killswitch-allowed by design. Ember programs run under launchd on a
  Mac and under the daemon's own supervisor (`sidecar.rs`) elsewhere.
- **THE EMBER HANDSHAKE LIVES IN TWO FILES (0.5.74).** The page's half
  is `assets/ember.js` (served pre-auth; ember pages load it instead of
  carrying a copy): it believes only `ev.source === window.parent &&
  ev.origin === location.origin` and always calls `location.origin`,
  never a `base` from a message. The dashboard's half is
  `assets/ember-shell.js`: `handOver` posts the token ONCE per src (a
  sandboxed frame can only be addressed "*", so a frame that has
  navigated elsewhere must never get it — app.js/desk.js posted it on
  every load until 0.5.74), `openLinks`/`openExternal` open what a page
  asks in a new tab with no opener. The node serves ember pages with
  `EMBER_PAGE_CSP` (since 0.5.102 everything a page loads or sends —
  fetches, scripts, styles, images, fonts, media, forms — goes to its node
  only; inline script and style allowed; no CSP stops a frame navigating
  itself away, so the consent screen still calls a page its publisher's
  code) and refuses them as a top-level document
  (`ember_page_top_level`). A new message type, or any other place that
  frames an ember, goes through these two files; `tests/ember-handshake`
  (CI, real Chromium) must keep passing.
- **AN AGENT'S RUN IS NEVER THE OWNER'S WORDS (0.5.74).** The idle local
  refresh imports Claude Code sessions at trust `self`, so it leaves out
  every session that opens with `hearthloom_core::AGENT_PREAMBLE_MARK`
  (what `agents::preamble` writes) or ran inside a configured agent's
  working folder (`agents::agent_workdirs`); the outcome lands as an
  `agent_task` episode instead. A new local importer that could capture
  agent activity must leave it out the same way. Read an agent's folder
  only through `agents::workdir` (it expands a leading `~`, 0.5.76): if
  the run and `agent_workdirs` saw different paths, the agent's sessions
  would come back as the owner's words. A node can stop
  importing its own machine's files altogether (`node.imports`, Peering
  page / `hearthloom node --imports off`).
- **THE FRIEND CEILING (0.5.63 — a fixed security hole, don't re-open
  it).** A key whose only scope is `friend` (what connecting a friend
  mints — it belongs to ANOTHER PERSON) reaches only
  `http.rs::friend_route_allowed`, default-deny, enforced in
  `auth_middleware`. Before this, such a key passed blanket auth on
  every route that doesn't call `require_scope` and could read the owner
  API and unlock the vault. A new friend-surface route must be added to
  that table AND call `require_scope(&auth, "friend")`; owner-side routes
  under `/v1/network/` (mycard, accesses) must stay out of it. Every
  other key that isn't the owner's meets THE KEY CEILING.
- **THE KEY CEILING (0.5.71 — a fixed security hole, don't re-open
  it).** An ordinary key that is not the owner's (`is_owner_claims`), not
  friend-only, not bound to a plugin and minted without grants reaches
  only `http.rs::KEY_ROUTES` — default-deny, matched on the router's
  TEMPLATE (axum `MatchedPath`, so /v1/notes/vaulted never reads as
  /v1/notes/{id}), enforced in `auth_middleware` after the grant ceiling.
  Before it, ~200 routes checked no scope: a `notify` key could mint an
  admin key, install a plugin or relabel private records. A new route is
  owner-only for such keys until listed — list it under the narrowest
  scope; `test_every_listed_route_exists` keeps the table honest. Key
  management also needs `require_key_admin` — except the paired phone
  minting a SCOPED key (`device_mints_scoped_key`: grants, no scopes), as
  the iOS app does for its capture key. A write by any key that
  isn't the owner's lands under `agent:key:<name>` (`write_actor`) —
  never the body's actor.
- **THE BROWSER RULE (0.5.71).** CORS is granted only to bearer-key
  requests (`cors_bearer`: a preflight that won't send `authorization`,
  and any keyless response, get no Allow-Origin). A KEYLESS request a
  page on another site made (`Sec-Fetch-Site` cross-site/same-site, or an
  `Origin` that isn't the Host) is refused on every non-static path, and
  a node with no login answers keyless calls only on a loopback Host or
  the host of `HEARTHLOOM_DASHBOARD_URL` (DNS rebinding; the installer
  asks for that address). On a no-login node a keyless request IS the owner: never
  widen `cors_bearer` or exempt an API path from
  `foreign_browser_request`. The ONE exception (0.5.75) is the sign-in:
  hearthlaunch's "Open" is a form POST from its own site carrying an
  issuer token, so `POST /v1/auth/login` passes the middleware
  (`is_sign_in`) and `auth_login` admits only that token from another
  site (`foreign_sign_in_refused`; a foreign password would be login
  CSRF). 0.5.71–0.5.74 refused it, and a hosted node has no other way in.
- **THE OAUTH SERVER (v84, daemon `oauth.rs`, core `store/oauth.rs`).**
  On only when `HEARTHLOOM_DASHBOARD_URL` is https (`oauth::public_base`;
  every route 404s otherwise and access tokens aren't accepted). Its
  documents (`/.well-known/oauth-protected-resource[/mcp]`,
  `/.well-known/oauth-authorization-server`) are core routes registered
  before the embers' catch-all, and `plugins::valid_publish_path` refuses
  `/.well-known/oauth-*` and `openid-*` (any case) — an ember there could
  name another authorization server. Pre-registered clients only (no DCR,
  no CIMD), made by the owner with the vault open for an AGENT-BOUND key
  (`/v1/oauth/clients`, in no key table, off the ember read list). A bad
  client or redirect address is an error PAGE, never a redirect; PKCE S256
  only; codes single-use, 10 min, in memory; `iss` on every authorization
  response. An access token (`hloa_…`) is looked up in `auth_middleware`
  on EVERY request (never cached: token live, client live, key live) and
  yields its key's claims — then every ceiling applies as for the key, and
  `key_access` refuses a stopped agent — but reaches ONLY `/mcp`. A 401 on
  `/mcp` carries `WWW-Authenticate: Bearer resource_metadata=…` while it is
  on. `/oauth/token` + `/oauth/revoke` are pre-auth (client secret, Basic
  or post, compared on hashes in constant time); `/oauth/authorize` is
  pre-auth and checks the owner's session ITSELF; its GET is the one
  keyless path THE BROWSER RULE lets a foreign site reach, to RENDER only
  (`oauth::is_consent_view`) — the decision is a same-origin POST
  (Sec-Fetch-Site same-origin, or this node's Origin) with a token MACed
  over the session and every request parameter (`consent_token`). The
  page runs no script, can't be framed and names the client kind, the
  connection, its reach and the redirect host. A signed-out browser on a
  self-hosted node goes to `/?next=/oauth/authorize?…` and `app.js
  oauthReturn` brings it back after the password sign-in (only that path
  is followed); a hosted node's sign-in lands on `/`, so its page says
  sign in in this browser, then Continue; a node with no login refuses
  consent. NOTHING DONE WITHOUT A CLIENT'S SECRET OR THE OWNER'S SIGN-IN
  USES UP THEIR TURN (`within_limit`): token and revoke requests
  authenticate FIRST and count against their client only then
  (`PER_CLIENT`); a failure counts against its address, which past
  `PER_ADDRESS` is told to wait — a request from it that authenticates
  still goes on (an address can be shared); the consent page counts only
  requests without the owner's session. Behind a proxy on this machine
  (a loopback socket) the address is the last X-Forwarded-For entry
  (`remote_address`), on Fly `fly-client-ip`. A code redeemed while its
  exchange is under way is refused and marks it `replayed`, and that
  exchange revokes what it issued instead of handing it over.
- **FRIEND GROUPS (v54): A UNION OF GRANTS, NEVER A CROSS-PRODUCT.**
  Every friend-surface read starts from `Store::access(friend)`
  (store/groups.rs → `FriendAccess`): the direct grant plus one grant per
  group the friend is in. Ask it per question —
  `access.spheres(|g| g.has_class("tasks") && …)` — so a class from one
  grant never pairs with a life area from another; `access.ceiling()` is
  for the advertised `offer` ONLY, never enforcement. Item-share lookups
  use `access.share_target(column, param)`, never `friend = ?`. A group
  inherits no template and has no floor (`resolve_group`); membership
  counts only behind a live direct grant (`access` begins with
  `effective_grant`). Share targets `group:<id>` live in
  `shared_items.friend`; no connection may be named `group:…`. Group
  rows sync whole on every /v1/sync/sharing page, outside the cursor
  (their stamps can run ahead of the clock — `next_stamp`). A new friend
  read that calls `effective_grant` directly silently ignores groups;
  one that flattens grants over-shares.
- **THE EMBER READ SURFACE IS AN ALLOW LIST (0.5.102,
  `plugins.rs::EMBER_READABLE`).** An ember's `read` key reaches only the
  GETs under the record's read prefixes listed there (on segment
  boundaries, `under`; `EMBER_UNREADABLE_WITHIN` carves out inside one),
  and the KEY CEILING does not apply to it. Until 0.5.102 it was a deny
  list, so every new GET was an ember's by default: the mutations log, the
  node list, retirements, Ask's history and the sharing views were. A new
  record-read route an ember should see is added to the list; an owner
  view never is. A GET that ACTS — runs Ask, spends tokens, hands work to
  agents — also checks `require_owner` itself.
  `test_the_ember_read_surface_lists_only_record_reads` keeps every entry
  pointing at a registered route.
- **THE OWNER GATE (0.5.65).** Only the owner unlocks the vault or turns
  a key into a session: `http.rs::require_owner` — a signed-in session
  (or open-posture loopback), an admin key, or a paired-device key
  (`is_owner_key`: holds `read` + `ingest` + `notify`, what pairing
  mints; the phone unlocks with its PAT after Face ID, so do NOT narrow
  this without changing the app). Any new route that reveals private
  material or confers the owner's reach goes behind `require_owner`,
  never `require_scope("read")`. Don't mint integration keys with all
  three device scopes — that makes them owner keys. AN EMBER'S KEY IS
  NEVER THE OWNER'S (0.5.102): an ember may be granted all three, so
  every owner check asks `is_owner_claims`, which refuses a key the daemon
  minted for an ember (`plugin:<name>`, `plugin-ui:<name>` —
  `is_ember_key_name`) whatever it holds; the scope-only `is_owner_key`
  is private to it. And such a key whose ember is switched off (so not
  plugin-bound: `plugin_for_key` reads enabled rows) reaches NOTHING
  (`auth_middleware`, right after the plugin ceiling) — without that it
  met only the ordinary key ceiling, which reaches further than an ember. Before, such an ember's ingest kept `trust: self`
  and the owner gate opened to it on the routes its ceiling reaches
  (`test_an_ember_with_the_phones_scopes_never_writes_the_owners_words`).
- **SCOPED KEYS (v52): THE GRANT CEILING.** A key minted with `grants`
  reaches only `KeyGrants::permits` (store/api_keys.rs) — default-deny,
  enforced in `auth_middleware` right after the plugin ceiling. A new
  route a scoped key should reach must be added to THAT table; nothing
  else opens it. A scoped key never sees private data (it can't unlock,
  and the vault is per viewer), `/mcp` re-checks grants per tool, and
  every write by a scoped key is recorded under the server-fixed actor
  `agent:key:<name>` (`write_actor` / `ApiKeyClaims::agent_actor`) —
  except a key the owner minted `own_device` (one of their own devices:
  the phone's lock-screen capture, a Shortcut), whose writes are the
  owner's words (`human:device:<name>`; captures `adapter:capture:<device>`)
  and which reaches nothing more —
  the activity list and Undo trust that, so a new write handler a scoped
  key can reach MUST use `write_actor`, never the body's actor. A
  `grants` column that fails to parse reads as deny-all, never as an
  unscoped key. `key_requests` holds a minted secret for ONE collection
  and erases it.
- **WHAT AN AGENT CAN SEE IS ONE TABLE (v87, core `store/sees.rs`, daemon
  `agents/looks.rs` + `agents/jobs.rs`).** `SEEN_KINDS` lists every kind of
  data an agent or connected app can be given: memories and health (decided
  by the clearance), notes, tasks and goals, agents and their jobs (off /
  status / reports), sources read in place, AI usage and cost (each a switch
  in `governance.sees`). It drives the enforcement AND every word about it:
  the card, the form, the sign-in page, MCP's `initialize` and `search {in}`,
  the restricted Ask's prompt, the CLI. Never write a second list or a
  sentence about reach by hand: use `sees_label` / `kinds_seen`.
  `TABLE_KINDS` decides every database table; a new one fails
  `test_every_table_has_a_decision` until it is a kind, another door or
  never. A new KIND needs its row, a look, and a line in `sees_tests.rs`
  (`TELL`).
  FAILS CLOSED: no entry, an unknown kind or level, an unreadable row and an
  older node's row are off. NOTHING IS WIDENED SILENTLY: a kind never decided
  is off and the card asks once (Turn on / Keep off); an explicit OFF also
  hides that kind's saved copies (`SeenKind::saved_as`:
  `ReadScope::without_saved`, `SavedHidden` in `episode_guard` and the
  backstops; an agent's own reports stay its own) and closes `/v1/notes` and
  `/v1/tasks` to an ordinary agent's key (`route_refused`), which undecided
  leaves as they were. Presets: `all` and `everything_but_health` turn every
  kind on; `compartments` and `none` decide nothing beside the memory.
  ONE LOOKUP for Ask, for direct MCP lookups (`search {in}`, `fetch` of an
  id it gave) and for the owner's preview: `looks::look`, under the same
  `KeyAccess` (`Live`). Read only: it starts, approves and stops nothing, and
  counts no view. Inside each kind the compartments and content labels hold:
  a row with only a life area by that area; a source only when the clearance
  names it. WHAT A JOB SAID IS DECIDED BY ITS REPORT AS IT IS NOW
  (`Store::agent_task_report_labels`, read past every filter, then
  `flow_check`; `looks::job_words`) before its raw result, its error or a
  guess from it is used: a report in the vault, taken away or outside the
  reader's compartments shows none, and never reads as one that isn't there.
  An agent's own jobs are no exception (`with_own_reports` alone lets its own
  through). Nor is a to-do's area: it lets the request through, never the
  report, whose writer must also have been cleared for no more than the reader
  when it ran (`coordination::run_words_label`, as messages carry). Why Hearthloom held or refused a job is a fixed phrase to anyone
  but the owner (`jobs::REASONS`): its own text can name a budget, an account
  or a folder. LOOKS RUN OFF THE RUNTIME WITH A LIMIT (`looks::aside`,
  `LOOK_TIME`), an answer's titles too (`titles_of`): a mount can hang. A
  source that couldn't be read says `looks::UNREAD`, never its own error, and
  still taints. A SHORT ANSWER SAYS SO (`Found::says`: how many of how many;
  a source not searched is named). An agent of NO MEMORY stays one for
  messages and boards whatever is switched on (`coordination::reader_for`),
  and its words carry the areas its other kinds keep to (`words_label`). A vault-born job is
  never listed; what others wrote taints the reader's running tasks
  (`taint_from_look`). `jobs.rs` makes a job's history from the existing
  statuses — no state of its own — and says "likely" for a guess.
  Refusals are kept per agent and kind on this node, never what was asked.
  Changing a switch and the preview need the owner with the vault open
  (`/v1/agents/sees`, `/v1/agents/sees/preview`; off the ember read list, in
  no key table). A change of memory and switches comes in ONE request
  (`/v1/agents/clearance` takes `sees`), so its key is judged by both; the
  screens send only the switches the owner moved, and ask first when a save
  would end the key. It syncs on the agents leg by its own stamp (`sees_lww`;
  a tie opens less) and moves with the agent — only to a node that keeps it
  (`roles.agent_sees`, `agents::SEES_ROLE`: `move_refusal`), and it is set
  only for an agent whose host does.
- **CONNECTED APPS ARE AGENTS HEARTHLOOM NEVER RUNS (daemon
  `agents/connections.rs`).** ChatGPT, Claude, Claude Code, Codex or
  another MCP client is an agent of harness `connection`
  (`Harness::connected_app`, `agents::is_connected_app` — the one test;
  never its name): `ask_may_not_use` refuses it whatever its charter says,
  `dispatch` refuses it before any policy, `orders::checked_input` makes
  no order for it, its bridge runs nothing, `guidance` never suggests it,
  `movable` refuses to move it (its key is node-local) and
  `mint_agent_key` refuses it. It keeps the clearance, charter, talk list,
  boards and stop switch of every agent. Its ONE key is bound to it
  (`grants.agent`), reads memory (proposes only when the owner allowed
  it) and, through `/mcp` alone, the kinds of data switched on for it; it has
  no tasks/notes/capture grant, and carries `grants.mcp_only`: `permits`
  refuses it on every path but `/mcp` (not even `/health`) —
  `test_a_connections_key_is_refused_on_every_route_but_mcp` sends it to
  every route the router registers. A stopped connection's key is refused
  by `key_access` (as every agent's); revoking one revokes its keys and
  stops it, keeping the row. Routes `/v1/agents/connections*` (under
  `/v1/agents`, off the ember read list — `/v1/connections` is the social
  registry, which embers read): list/show owner, create and replacing the
  key owner + vault open (they set a clearance), revoke owner only. The
  secret is in the create/key answer ONCE and nowhere else; grants are
  checked before the agent is written, and a failure part way undoes it.
  HOW IT SIGNS IN: `sign_in` (oauth | key) and `redirect_uri` live in the
  agent's config, which the store keeps only because they are in core
  `agents.rs::CONFIG_KEYS` (`clean_config` drops any other key silently —
  a new connection setting goes there too, or the default decides).
  `sign_in_for` decides before anything is written: ChatGPT OAuth only
  (refused where OAuth is off — it can't send a key), Claude OAuth where
  it is on, else the key; the others the key unless asked; `other` with
  OAuth needs its one https `redirect_uri`. An OAuth connection is NEVER
  shown its key's secret (`shown`: the key's id only) — its client's
  secret, once. Replacing the key RE-POINTS its live clients to the new
  key and revokes their tokens in one transaction
  (`Store::oauth_clients_repoint`) — never revoke and remake them, which
  would have the owner paste a new secret into the app; `new_client`
  revokes them and makes one; revoking the connection revokes its
  clients. A connection that reads `none` has no key, so no client. Its
  key may carry Ask (`grants.ask`, the daily cap); those asks run
  restricted (Ask invariant (h)). Tests: the OAuth base is thread-local
  (`oauth::set_test_base`), carried into `scoped::spawn_blocking` under
  `cfg(test)`; test code that reaches `public_base` on another thread
  enters it (`oauth::enter_test_base`).
- **AREA-LIMITED KEYS (`grants.areas`), GENERALISED TO COMPARTMENTS
  (v74, `store/compartments.rs`).** The limit is part of the per-THREAD
  read scope (`ReadScope` = vault viewer + compartment filter) that
  `Store::scope_guard` / `episode_guard` / `scope_hider` apply;
  `auth_middleware` enters it around every poll of the request
  (`crate::scoped::Scoped`). A filter names life areas, sources and
  Projects (`grants.compartments`, or an agent's clearance via
  `grants.agent`; `grants.areas` reads exactly as before — a bare area is
  `area:<it>`). Episode reads use `episode_guard(alias)` (all three
  kinds); rows that carry only a life area use `scope_guard` and are
  admitted by the areas alone, so an unconverted episode read under a
  source/Project filter shows less, never more. Unknown labels are
  dropped (narrow). A later kind (a client) adds a `Compartment` variant
  and its two predicates (`episode_sql`, `admits`, kept in step by a
  test) — the enforcement points stay. Work a request hands to another
  thread keeps the filter only through
  `crate::scoped::{spawn_blocking, spawn}`, and reads must go through
  the guards, never a hand-written `!= 'private'`. That is why such a
  key's Ask runs RESTRICTED (Ask invariant (h)) and `read_query` errors
  under a filter. Before adding a GET to the scoped-key table,
  check both; see `test_area_filter_limits_read_surfaces` and
  `test_compartments_filter_by_area_source_and_project_across_threads`.
- **`custom` endpoint + per-tier routes are NODE-LOCAL** (`llm.custom.
  base_url`, `llm.route.<tier>.{provider,model}`): they never join the
  LLM sync envelope, and `llm.model.<tier>` keeps meaning "the ACTIVE
  provider's model" because it does sync. A loopback address pushed to
  the peer would silence that node's thinking passes.
- **MAIL TRIAGE LABELS, NEVER ACTS (0.5.92, `mail_triage.rs`,
  store/mail.rs).** The sorter has NO tools (Claude Code `--tools ""` +
  `--json-schema`, or `llm::call`), thread text sits inside defused
  `<thread>` fences, and a label whose quoted span isn't in the thread is
  only `fyi` (`checked`). Private threads (a privacy rule, or a private
  memory of the message) never reach a model (`mail_threads_to_triage`),
  and each batch's memories are looked up again just before, by every key
  `observe` used (the thread index's `memory_refs`, v70;
  `mail_triage::for_model`, which makes such a thread private; a message
  recorded before v70, or a latest message another node recorded, gets
  its keys from its live archive, and a thread whose keys can't be read
  there waits, unsorted and unlabelled; while mail is held
  it sorts nothing and writes nothing).
  `mail_triage::seen` makes the checks a message read in place meets: the
  memory looked up by the import's key (`virtual_source::mail_key` — a
  parser's reading of a Message-ID with a comment beside it, or of the
  last of two Message-ID headers, differs from it) in every mail source
  (`MailPrivacy::key_found`), and the rules over the
  whole decoded message (`mbox_text::privacy_text`); errors count as
  private.
  Rules are owner-only (`require_owner`; mail never writes one). Threads
  form only from decision-worthy mail (Primary not from the owner, rule
  matches, replies to an existing thread); thread ids hash the root
  message id so every node agrees. "From the owner" means from ANY of the
  owner's addresses (`mailboxes::owner_addresses`, passed to `seen` as
  `mine`) — never compare with one connected address. Each thread is
  sorted once, on the node that handles its mailbox (`mailboxes::duty`,
  `mail_threads_to_triage_for`). `/v1/mail` is off the ember read list;
  embers get mail only through `mail.watch` (below). A new shadow view
  needs its DROP (`test_every_shadow_view_is_dropped`).
- **EMBERS SEE MAIL ONLY THROUGH `mail.watch`, AS MUCH AS THE OWNER
  SAYS (0.5.93, mail_embers.rs, store/mail_watch.rs).** An ember's
  watches are checked where Gmail is watched (`on_seen`; class-waiting
  watches at `on_classified`) and matches queue per ember. The view
  (`headers` | `snippet` default 300 chars | `full`) is applied at
  DELIVERY (`deliver` → `shown`), never at match time, so the owner's
  change reaches what's queued; delivery re-checks privacy (a rule or a
  private memory added since holds a match back, failing closed; a match
  keeps only the parsed Message-ID, so the memory is found under any key
  the import can have given it — `virtual_source::MailPrivacy::found`);
  while that can't be told (mail held, the record unreadable) it delivers
  nothing and the cursor stays, so nothing is passed over for good. Private
  or from-the-owner mail never queues, and neither does mail of a mailbox
  the owner hasn't let embers see (`mailboxes::embers_see`,
  `mail.embers.<id>`: on for the first mailbox, OFF for an added one —
  adding a mailbox never widens what an ember sees). An empty watch filter
  matches NOTHING (0.5.98): a filter this build can't read parses as
  empty, and before the fix it matched every message. The scope lives on the plugin row
  (`granted_scopes`), not the key — `mail.watch` isn't an API-key scope,
  so the key gets the rest and an ember can't hold `mail.watch` alone.
  The self routes check it in the handler (`mail_watcher`): every plugin
  key passes `/v1/plugins/self/*`. Uninstall forgets the ember's watches,
  view and queue (`mail_watches_forget`). A new route that hands embers
  mail goes through `deliver`.
- **SEVERAL MAILBOXES (0.5.98, mailboxes.rs).** Never read
  `GMAIL_IMAP_*` directly — go through `mailboxes::all()`/`find()`. The
  FIRST mailbox keeps the names it always had (GMAIL_IMAP_USER/PASSWORD,
  `archives/gmail-live.mbox`, source `gmail-live`, `gmail.watch*`,
  `mail.backfilled`) so an upgrade re-pulls nothing and an older build
  still reads it after a rollback; added ones are sealed as
  HEARTHLOOM_MAIL_<ID>_{USER,PASSWORD} with `gmail-live-<id>` and
  `.<id>`-suffixed settings (`Mailbox::key`). The id is a hash of the
  lowercased address (`id_for`), so every node agrees, and a connect of
  an address already here keeps its slot (`slot_for`). Who handles a
  mailbox's threads and drafts is `mailboxes::duty`: the smallest live
  node id among those that watch it; a mailbox nobody live watches (and
  "" from before 0.5.98) falls to the smallest live node that watches any;
  a live pre-0.5.98 mail node with a smaller id handles everything, as it
  does itself. The node list's `roles.mail` stays a boolean (older nodes
  compare it to `true`); `roles.mailboxes` is additive.
- **DRAFTS NEVER SEND, AND TOUCH NOTHING ELSE (0.5.94, mail_drafts.rs,
  gmail_imap.rs `save_draft`, adapters mail_compose.rs).** The only write
  to the mailbox is an APPEND of a new message, flagged `\Draft`, into
  the folder marked `\Drafts`. Never add SMTP, a send, or a STORE/EXPUNGE/
  MOVE on another message — asking again adds another draft rather than
  replacing one the owner may have edited. The drafter of a mailbox is
  one node (`mailboxes::duty`: the smallest live node id among those that
  watch it; a request records its mailbox in `mail_drafts.account`, from
  its thread or its ember match), the draft is saved in the mailbox the
  person wrote to, from that address when it's one of the owner's
  (`pick_from`: X-Gm-Original-To, To, Cc, Delivered-To — an alias's mail
  is answered from the alias), the model has no tools (`mail_triage::ask_structured`),
  other people's mail sits in defused `<message>` fences, and any private
  message the draft would read refuses the draft. Headers built from
  other people's mail go through mail_compose's cleaning (no CR/LF, ids
  and addresses validated) — the message stays 7-bit. An ember's draft
  (`mail.draft`, plugin row only, like `mail.watch`) answers only a
  message its own queue holds, to the sender, ≤20 a day.
- **THE SERVER NAMES EVERY WRITER THAT ISN'T THE OWNER (0.5.96).** On
  `/v1/ingest`, every device feed and the virtual-source register and
  promote routes (an ember's `ingest` key reaches both), `http.rs::ingest_actor` decides the
  actor: a peer by this node's name for it, an ember by its name, any
  other key via `write_actor` (`agent:key:<name>`, own-device keys
  `human:device:<name>`); only the owner names an adapter. MCP checks an
  ordinary key's scopes per tool (`mcp.rs::call_tool`: `read`|`mcp` read,
  `mcp`|`write` propose, `write` commit) and its writes go through
  `write_actor`. A new route that writes for a key uses one of the two.
  A registered name changes only for the owner or the writer the
  mutation log records as its maker, and a source row of another kind
  never does (`Store::register_virtual_source_as`). Each registration is
  recorded under a key of its own; a record under the name's bare key is
  an earlier build's, which recorded only a name's first registration, so
  it names no maker and only the owner changes that name
  (`browse.rs::registrant_of`).
- **THE FIRST LOGIN NEEDS PROOF (0.5.96, setup_code.rs).** `auth_bootstrap`
  takes the node's one-time setup code (`<home>/setup-code`, 0600, spent
  on use), or on a node with `HEARTHLOOM_PROVISIONER_SECRET` only the
  provisioner's control token (`X-Provisioner-Token`; a provisioner
  sends one). `GET /v1/auth/setup-code` answers only a connection whose SOCKET
  address is loopback (`ConnectInfo`, served with
  `into_make_service_with_connect_info`) with no forwarding headers —
  never trust a Host header for "this machine". Never log the code.
- **THE DASHBOARD HOLDS NO KEY, AND ASKS ONLY FOR ITS OWN API (0.5.96).**
  No API key in localStorage/sessionStorage: "sign in this browser" trades
  an owner key for the HttpOnly session (`/v1/auth/session-from-key`).
  `app.js::apiPath` refuses any path outside `/v1/` and `/health` or with
  a dot-segment (plain or `%2e`), a backslash or `//` — views build paths
  from the address bar, so keep every request on `api`/`apiPost`/
  `apiDelete`. An ember page opens only a page the ember declared.
- **A CALENDAR SIGN-IN BELONGS TO ITS CLIENT; CODES ONLY TRAVEL (0.5.97).**
  The refresh token is sealed with the client ID that made it
  (`GOOGLE_CALENDAR_CLIENT`; absent = the own client, pre-0.5.97) and
  refreshes use that client's secret (`secret_for`: own, shared Desktop
  from the registry's `/.well-known/hearthloom-oauth`, hosted Web from the
  provisioner) — never "the current client". A pending sign-in is used up
  only by its own state (`complete` checks before taking), so the loopback
  listener and `/oauth/google/callback` ignore stray requests and record no
  error for them. `/oauth/google/callback` is pre-auth AND static-class (a
  same-site navigation from Hearthlaunch): its credentials are the state
  this node signed and the PKCE verifier only it holds — never add cookie
  or session logic to it, and never forward or log the code. Tokens this
  node signs for Hearthlaunch (`provisioner::sign_for_provisioner`) carry a
  purpose (`google-relay`, `google-web-client`, `oauth-relay`) that
  Hearthlaunch checks; `test_node_tokens_match_hearthlaunchs_vector` pins
  the format to the provisioner's verifier.
- **GOOGLE CALENDAR IS FREE/BUSY ONLY (0.5.95, google_calendar.rs).**
  Scopes stay `calendar.freebusy` + `calendar.calendarlist.readonly`
  (+ `openid email` for the account's name): never a scope that reads
  event details or writes, without the owner deciding it. The client is
  the owner's own (Desktop app); the refresh token is sealed with
  `set_env_vars`, access tokens live in memory, and the sign-in's PKCE
  verifier and state never leave this node's memory (`PENDING`, 15 min).
  `/v1/calendar` is owner-only and off the ember read list. `set_client`
  saves nothing Google hasn't accepted (`check_with_google`: a made-up
  refresh token — `invalid_client` = wrong pair, `invalid_grant` = right
  pair); the owner's input may be the downloaded JSON, so never log it or
  echo it back in an error. Drafts get free
  windows only for replies about a time (`mail_drafts::about_a_time`), and
  the model may offer only those.
- **THE OPERATIONAL MIRROR: NODE-LOCAL COLUMNS STAY HOME, TIES SETTLE
  (0.5.91, store/sync.rs).** `NODE_LOCAL_COLUMNS` (a goal's `last_seq` /
  `last_checked` — a position in THAT node's mutations log — and a note's
  `views`) are never exported, are dropped when an older peer sends them,
  and survive an INSERT OR REPLACE. A column the receiver lacks is
  ignored (wire-compat per field). LWW uses `updated_at` where a table
  has one; equal stamps with different contents go to the greater
  canonical form so every node keeps the same copy; a table that only has
  `created_at` still takes the incoming copy (its stamp can't tell an
  edit). A writer that changes a mirrored column must bump `updated_at`
  — goals didn't, and with two spokes their copies traded places at the
  hub every cycle (the "mirrored":3 of 2026-11-03→05).
- **PEER SYNC IS MULTI-MASTER MERGE, NEVER REPLACE-ALL.** Both nodes are
  authoritative (the owner works on both). `apply_operational`
  (store/sync.rs) upserts each row by `id` under last-writer-wins (newer
  `updated_at`, else `created_at`) and NEVER `DELETE FROM <table>`; rows unique
  to the receiver survive (union). The relationships leg merges per logical
  key (entity + kind + t_valid), NOT by the per-node-random relationship id.
  The LWW gate reads the local timestamp as `Option<String>` (NULL-tolerant —
  a legacy NULL 500'd the whole mirror on 2026-07-27). Re-introducing any
  `DELETE FROM`/replace-all here re-breaks the data-loss incident. Deletes
  propagate ONLY via the journal-sync leg (0.5.39, `/v1/sync/journal`):
  `apply_journal` replays entries idempotently by `entry_id` and a `delete`
  tombstone at-or-after the local row's stamp removes the row (LWW — a newer
  local edit survives). That is the ONE cross-node deleting leg; the mirror
  has a matching resurrection gate (skips a sender row older than a local
  delete-tombstone) — remove either and purge/resurrection bugs return.
  Received journal entries get actor `peer:<name>` (that IS the echo guard;
  `journal_export` filters them).
  **An apply must count only rows it CHANGED** (0.5.70): a sync step that
  sees changes touches the bus, and the bus schedules the next sync — so
  re-applying identical rows and counting them made the laptop sync every
  ten seconds forever (0.5.68). `apply_operational` skips a row identical
  to the local one; the LWW legs skip `>=`-stamped rows.
- Identity is attribute-based and claimable: `identity claim` binds an
  email/handle to an entity (creating a missing Person, merging a previous
  owner reversibly); reads must stay merge-group-aware (dossier/recall/
  traverse/ribbons resolve the group). Identities and entities carry scopes;
  episode scope is inferred (project > identity > `personal`) when not
  explicit; scope labels are correctable (`hearthloom scope`, incl.
  `--by-source`, and the idle-time LLM classifier), episode content is not.
- Episodes are append-only; edges are bi-temporal
  (`t_valid/t_invalid/t_created/t_expired`) — contradicted edges are
  invalidated, never deleted; merges are reversible events (bias to
  under-merge; low-confidence candidates go to `merge_review_queue`).
  **`sweep_case_duplicates` must never absorb a human-declared entity**
  (`declared_importance>0`) or two entities joined by a `contains` edge:
  a declared Project ("Hearthloom") named like its auto-minted repo
  ("hearthloom") is intended, not a duplicate — the sweep ate it twice
  before this guard (2026-07-11). `declare_project` also retires any
  pending same-name review as `distinct`. `project_repos` filters
  contains-children to `type='Project'` so a repo's file Artifacts never
  render as "repos"; `entity_dossier` resolves id-or-name (id-first) so a
  modal can open the exact entity past a case-collision.
- Raw episode content is never discarded after extraction.
- **`#r<n>` SUPERSEDES ONLY FOR `REVISIONED_SOURCES`** (ingest_apply.rs:
  photos, visits, contacts, trips — 0.5.66; coordination — v79, a thread
  settled again, refs `thread:<th_… server id>`, and in
  `OWNER_ONLY_SOURCES` so no ingest key writes under it). A source whose
  `source_ref` a third party can choose (mail Message-ID, calendar UID, a
  URL) must never be added: it lets a sender hide a known record. **The one other
  path (0.5.82): an ember revises only what IT wrote** —
  `provenance::plugin_revision` + `same_writer_sql`: a `#r<n>` whose writer
  is `plugin:<name>` (the batch actor here; the sent origin's writer on a
  peer) supersedes only base/lower revisions whose RECORDED writer
  (`episode_origin.writer`, or an unrecorded local row's own actor) is the
  same. Unknown writer → nothing (fail closed). The base is matched
  exactly (`base_or_revision_sql`), never with LIKE — the ember chooses
  the ref. ArrivalRules applies the same check. Never widen this to other
  writers: the owner, importers and other embers write under names an
  ember can also use. **And the growing sources** (`GROWING_SOURCES`:
  chrome, imessage, claude-code — owner-only; core `store/growing.rs`):
  every read of a day/session lands as `<base>#r<n>` — the first read
  too, so two nodes' first reads holding different counts are different
  episodes (one shared ref let each keep its own text forever); an
  unversioned `<base>` is an earlier version's — `n` = items
  held (`growing_items`: the TRUE count the adapter writes ahead of any
  third-party text — `<n> visits` / `messages: <n>` / `turns: <n>` — so a
  capped text still counts; a text from before is counted by its lines;
  a chat-day counts at least its `[HH:MM] ` lines too, so lines a message's
  own text holds weigh alike in every copy and an earlier version's day
  holding a pasted log never holds back the messages after it — a day
  whose messages hold such lines writes how many the whole day holds,
  `lines: <m>` on its second line, so a long day's text that leaves the
  log out still counts it),
  decided ONLY by daemon `local_import::prepare` on the paths that read
  this machine's files (refresh, `/v1/ingest/local`, inbox, non-peer
  `/v1/ingest`; always on a blocking thread) — never on a peer's batch. A
  stored one lands again only when it holds more than the fullest copy.
  On arrival (`Arriving`) the copy holding the most stays live: a
  revision ranks by its `n`, the unversioned base by its text's count
  (it can differ per node), a tie goes to the revision; it lands behind a
  standing (live or retired) copy that outranks it, else puts every one
  it outranks behind itself — a retired one via `retire::undo_behind`, so
  an undo leaves one copy in view. A RECORD is all copies of a base plus
  the copies `settle` put behind one another (a Chrome profile day and
  the named day it replaced) — `growing::other_copies`, which also reads
  a retired copy's saved mark, both ways (from a profile day, the named
  day's saved mark naming it). A new copy takes the record's label (the
  latest stamped label on any copy, else the fullest copy's) and its
  retirement (any retired copy). A PRIVATE LABEL HOLDS FOR THE RECORD:
  a copy landing private is stamped (the record's stamp, else now) —
  except a peer's copy private by its sender's label, or by a label here
  with no stamp: the episode leg carries no stamp, and the label can be
  older than the copy (one it inherited where it was made), so any stamp
  chosen here (now, when it was first written) could outrank a decision
  made in between. It lands stamped `growing::UNKNOWN_TIME`, which sorts
  below every real stamp: it reaches only the copies here that carry no
  stamp, any real stamp outranks it, and — being a stamp — it travels on
  the scope leg to the nodes holding those copies with none (never leave
  such a label NULL: the scope leg skips unstamped rows, and the node that
  sent the copy would keep its own copies out of the vault). The sender's
  own stamp comes on the scope leg and spreads as below.
  Every path that labels an episode private — arrival, `set_episode_scopes`,
  the scope leg (`apply_scope_changes`), privacy rules, a Project cascade,
  `label_private_on_reimport` — calls `growing::spread_private`, which
  gives the other copies the same stamp unless labelled since (LWW, a tie
  to private) — copies already private under an older stamp take the
  newer one (only a stored stamp spreads that way: a `now` fallback would
  restamp them on every call). The scope leg takes a newer stamp even
  when the label is the same; both statements keep `scope` in their SET
  list, which the relay-stamp trigger follows. A label taken OUT of the
  vault stays on the copy it was given to. Retiring one copy retires the
  record (`covered_episodes`, also when the target arrived retired
  first), and a copy arriving retired retires the record's other copies
  (gathered BEFORE it is marked — the mark replaces its link) and, at the
  end of the batch, what the copies it took seeded, and a cascade of the
  arriving copy that came first (`ArrivalRules::retire_derived` — only
  for a batch that took copies held here, or took an episode alone that a
  cascade here names: a peer's cascade is the one thing such an episode
  can have seeded here, found by one pass over the cascades' refs on the
  index, `retire::cascade_seeds_among`). An
  opportunity whose memory a retirement took before the
  opportunity's episode landed lands retired (`ArrivalRules::covering`
  reads the row the retirement saved).
  A Chrome day keyed by profile
  puts a day stored under the profile's shown name (`chrome_named_ref`)
  behind it only when it holds it (`chrome_day_holds`: at least its visit
  COUNT, the visit it opens with, and every other visit line it shows
  unless the holder leaves lines out there and the held day leaves lines
  out too — a day shown whole is held only where each of its lines shows,
  so another profile's short day under the same name stays — lines collapse repeated
  titles, an earlier version's long day stops at `[truncated]`, a long day
  now keeps its first and latest lines around `[<n> lines not shown]`;
  titles are written on one line, and an earlier version's title across
  lines reads as one), in either arrival order — a same-named profile's
  day stays. A private import names that day too
  (`local_import::private_refs`), since `prepare` drops a profile day it
  holds. Their adapters keep every base
  ending in a part they write (`#<date>`, a session id with `#` escaped)
  so no outside string reads as a revision.
- **OWNER REPAIRS: A CORRECTED COPY REPLACES ONLY WHAT ITS RECORDED WRITER
  SAYS (v69, core `store/repair.rs`, daemon `repair.rs`).** A memory an
  earlier version stored wrongly (mail left encoded, an event holding its
  alarm's text) can't be imported again — the ref keeps its first text,
  and a retired ref never lands again — so the owner replaces it: the
  corrected copy lands as `<base>#repair:<16 hex of hash(title\nbody)>`
  (`replacement_ref`) and the base goes behind it. A replacement is an
  episode of a `REPAIRABLE_SOURCES` source (mbox, ics, openai,
  chatlog-chatgpt, apple-health) whose RECORDED
  writer (`episode_origin.writer`; a peer's from the origin it sent) is
  `REPAIR_WRITER` = `repair:owner` (`repair_of`) — NEVER the ref's shape:
  Message-IDs and UIDs are senders' choices, so a look-alike ref from an
  importer, another key, an ember, a peer's other writer or a peer that
  sends no origin replaces nothing (fail closed). Only
  `Store::repair_apply` writes as that writer: `apply_batch` refuses any
  `repair:` actor from every other caller (`apply_batch_as`), and
  `/v1/ingest` refuses it with 400 — keep both. It supersedes only the
  exact base it names (a range on the unique index plus an exact
  `replacement_base` check, never LIKE), and refuses a base that is
  itself a replacement. A REPAIRED RECORD is the base plus its
  replacements; every node settles it from what it holds (`settle`, on
  every arrival of a copy or of the base, and per run): the newest
  replacement (by when the newest run that made it began —
  `repairs.created_at` over `repair_copies`, rows every node converges on;
  the origin's `at` only while no run of it is known here, as it differs
  per node — then ref) whose run isn't undone stands, the
  others behind it; with none, the base stands and the replacements stand
  behind it — behind the base's id even when the base hasn't reached the
  node (an undone correction never stands in its place). Arrival order, a
  second repair and an undo converge. It is
  one record like a growing source's: a copy takes the record's label
  first (`RecordArrival`; private with the record's stamp), a private
  label on any copy spreads (`growing::other_copies` delegates to
  `repair::other_copies`, `spread_private` covers repairable sources,
  `label_private_on_reimport` too — so Message-ID lookups that read every
  row still find the old copy private) — and, unlike a growing source's,
  a label the owner takes OUT of the vault (vault open,
  `set_episode_scopes`) comes out for the whole record with its stamp
  (`repair::spread_unvault`: the copies are one item, and a hidden private
  copy would keep the message held) — only when that relabel took the copy
  out (a copy outside already, or left as it was, takes nothing out). An
  import that reads a record as private (`label_private_on_reimport`)
  reaches its corrected copies by the record's ref also where the base
  isn't stored (`repair::replacement_ids`). Retiring one retires all, a copy
  of a retired record lands retired, a run settled on a node that held a
  copy from before it knew the rule retires that copy too
  (`retire_with_record`, in `repair_settle_run`), and a settle on a
  retired copy rewrites what its undo restores
  (`retire::set_prior_superseded`).
  Settling deletes the map points of a copy that goes behind (the
  supersession rule), re-queues one that comes back
  (`location_scanned = 0`), and carries the extraction pass's
  `mentioned` links to a standing replacement; structural links come from
  the corrected draft, so a leaked alarm attendee drops out. A run's
  copies are the set `repair_copies` (v71): every copy the owner repair
  lands is recorded under the run its origin names (`apply_batch_as`),
  each run row carries its set on the repairs leg, and every node unions
  it (`repairs_sync_apply`, a run per transaction with pauses, on the
  blocking pool like every repairs route and the sync step; a run, undone
  or not, that brings copies a node didn't know of is settled there again
  — the corrections it made rank by when it began). A row
  sent again carries only the copies recorded since the peer's cursor
  (`repair_copies.recorded_at`): whoever records a copy of a run stored
  here stamps the run in the same transaction (`restamp_runs`), and a
  run's row arriving stamps the copies recorded before it — break either
  and a peer misses copies. A copy goes out on the page its own stamp
  falls in: a run stamped again past a page's end rides that page too when
  a copy of it was recorded within it (`repairs_sync_export`), or a peer's
  cursor would pass the copy before the run reached it. Never go back to the origin's
  `session` alone: two nodes that make the same correction before they
  sync hold one copy (its id is its content's) whose first-arrival origin
  names a different run on each, and an undo of either must reach it
  everywhere. A copy is undone when ANY run that made it is undone
  (`undone_arrival`, `undone_copy`). Undo stamps the run
  (`stamp_after` — whole-second stamps), each node settles the
  run again (`repairs_pending_here` / `repair_settle_run`, daemon
  `repair::catch_up` every cycle and after the leg — each run on its own:
  one whose settling fails is tried again next cycle and holds up no
  other), and what a run ADDED
  (a missing calendar occurrence, an ordinary `adapter:ics` import) stays.
  An undone correction is never made again by asking for it again (same
  ref), so the CLI's `repair undo` only explains that unless `--yes`.
  Routes `/v1/repair/{mail,calendar,chatgpt,health,copies,
  photo-days}`, `/v1/repairs`, `/v1/repairs/{id}/undo`: `require_owner` +
  vault open (`repair_allowed`), off the ember read list, not in
  KEY_ROUTES; one run OR UNDO at a time per node (`repair::try_start`,
  409), and `catch_up` waits while one runs (it would settle a run still
  landing); a run lands through `Store::repair_apply_work` (`repair_apply`
  wraps it; a record whose base never reached this node is repaired over
  its stored copies; its row records the counts of what landed also when a
  batch stops it part way). The repairs pull leg moves its cursor only past a
  page that applied (`sync.rs::take_repairs_page`: the row is the only
  carrier of an undo). Reports list episode ids, statuses and short
  reasons — never subjects, names or text. The mail scan reads EVERY
  archived copy under a Message-ID (`mbox_index::copies_of` +
  `offset_keyed_ids` — the index keeps later copies under `at:<offset>`)
  and takes only one outside Spam/Trash with the memory's event time and
  sender address; copies that pass and read differently → `ambiguous`; while
  ANY archive can't be read — index unreadable, out of date or missing, an
  enabled mount that doesn't answer (`mail_archives`) — every message is
  `archive_error` (never "not in archive", never a reading from the
  others: the unread one may hold the original or a second copy). Which
  memories it reads again is a heuristic (`still_encoded`, generous on
  purpose — short base64, a QP escape or two); the decoded original
  decides, and one that reads the same is only `unchanged`.
  The calendar scan replaces only a record whose original's recorded
  writer is `adapter:ics` (`RepairTarget::base_writer`; the phone's
  `/v1/ingest/calendar` writes the same source and UIDs in its own shape).
  An event stored under an earlier ref is found by UID and start
  (`Store::repair_same_event`), and a ref that begins `<uid>#` counts only
  when its tail is a start (`occurrence_shaped`) and the copy's Event
  entity holds `ics-uid` = that UID and not the whole ref
  (`event_is_uid`): UIDs are senders' choices (`meeting#other`). One
  that can't tell is `unmatched` — neither replaced nor imported. A file
  that can't be read is reported by name only (the importer's error can
  quote an event's title).
  A node older than v69 stores a replacement as a separate live episode
  — in view even where the base is retired, or private there alone, and as
  a hub it 404s the repairs leg so an undo doesn't pass — until it
  upgrades; the run row then reaches it and the catch-up settles it,
  labels and retirement included. So every node publishes `roles.repairs`
  = true (`agents::publish_self`, `repair::REPAIRS_ROLE`), the dry run
  names nodes seen in the last 30 days without it, and the node this one
  syncs through whenever it was last seen (`older_nodes`, over
  `agents::nodes_lacking`), and
  applying is refused (409) while one exists unless the request says
  `allow_older_nodes` (CLI `--allow-older-nodes`).
  **Sources with a revision rule of their own get no `#repair:` copy**: a
  run RE-MINTS them under that rule (`RepairWork::revisions`,
  `revision_of`: a growing source's `<base>#r<n>`, a photo day's
  `photos#<day>#r<n>`), still written as `REPAIR_WRITER` under the run's
  session so the run finds them. `copies` re-mints each day or session an
  earlier version stored under an unversioned base from its STORED text
  (`repair_copies_scan`; never the original files), named by its count; a
  base a copy holding as much already covers, one standing behind a copy
  that holds it, or one an undone run re-minted is left. Two nodes hold
  different texts under one such base, so each node re-mints ITS OWN when
  a `copies` run reaches it (`repair_settle_run`, kind `COPIES_KIND`) and
  the growing rule keeps the fullest in view everywhere — a re-mint keeps
  the base's links (`land_revisions`; extraction reads iMessage days
  again). Equal counts with different texts can't be told apart by the
  growing rule and stay as each node has them. A copy an undone run
  re-minted holds its `<base>#r<n>` ref for good, so it never counts as
  the fullest for a local read (`growing_latest` skips it), and a local
  read that names its ref puts it back in view by the growing rule
  (`growing::revive_undone_copy`, from `apply_batch`'s already-stored
  branch; never for a peer's or a repair's batch). That read is recorded
  (`repair::record_revived`, `repair_revived`) and travels with the runs
  that made the copy (`revived` on the repairs leg), and a copy in it is
  the read's, not the undone run's, on every node (`undone_arrival`): each
  node puts it back by the growing rule when the run settles
  (`growing::restore_revived`; a copy waiting behind the id of a base the
  node doesn't hold yet too, so the base arriving later lands behind it)
  — the other nodes can't read those files, and the read lands no episode
  of its own. Placing a copy so, and ranking a record's copies when a run
  settles, read no raw file with the store held: the copy's text and
  those it is measured against (an unversioned copy's, the Chrome days
  it's compared with) are read first (`growing::named_copy_texts`,
  `settle_texts`, `growing::Texts::Read`); one that wasn't read (it
  arrived since) leaves the copy where it is on a local read, and fails a
  run's settle (placing or ranking) for the next catch-up. `photo-days` re-mints
  ONLY an inflated count — the day shows a photo more than once, or the
  count it was minted with here is above the photos stored and keeps the
  finalize pass from adding the ones it lacks (a day that reads otherwise
  for another reason is counted `reads_otherwise` and left) — and ONLY when
  the points here — each by its own name and every replaced key's
  (`photo_replaced_into`) — cover every photo the standing copy shows (a
  cut list fails closed; `photos_missing` lets a point answer for one line
  per name it has had, so two lines of one name in one minute are two
  photos, never one point's duplicate) and name every place its `places:`
  line names;
  at a revision past every one stored, carrying the day's label; never
  again with the text an undone run re-minted (`PhotoDayRecord::undone`);
  and sets the ledger (`PhotoLedger`; the row before is kept under
  `repair.photo_days.<run>` and put back by the undo only while it still
  says what the run set — at the run's revision when that is higher, since
  the run's copy keeps its ref and the finalize pass mints at the ledger's
  revision + 1; a day with no ledger before gets the one the finalize pass
  adopts, `legacy` with the count in view). Every node checks coverage
  for itself: unlike a finalize revision (a superset of the union), a
  correction drops lines, so a peer's (writer `REPAIR_WRITER`) supersedes
  only the copies of the day in view there that it holds by THAT node's
  points and replaced keys (`photo::unheld_live_copy`; else it lands
  behind the copy in view — a node whose copy shows a photo the correction
  lacks keeps it; in either arrival order: a copy of the day arriving
  after the correction that the correction doesn't hold puts it behind
  itself, `photo::repair_copy_misses`), and is checked again when the run settles there and
  whenever the photos leg brings points of the day
  (`photo::settle_repair_copy`, from `photo_points_apply_and_settle` — the
  points and replaced keys come on their own leg, and a paged or failed
  one brings them after the run; the photos leg applies through that
  method, never `photo_points_apply`, on the blocking pool —
  `live_photos::apply_peer_points` — and moves its pull cursor only past a
  page that applied (`sync.rs::take_photos_page`); the day checked is the one the point
  stored here keeps, which a peer's time zone can put elsewhere) or this
  node's own feeds name points of the day (its Mac scan, the phone's
  stream: `photos_add_points_and_settle`, never `photos_add_points`; every
  point named that is stored here counts, changed or not, so a read again
  after a stop before the settling settles what that read changed). A photo day's base and revisions are
  one record for the private label: a copy arriving takes the day's
  (`photo::day_private` — a correction carries the label of the node that
  made it) and `spread_private` reaches every copy of the day
  (`photo::other_day_copies`). The finalize pass mints past every revision
  stored (`photo_day_max_revision`), never at a ref another node's
  revision already took — and past a revision its ledger didn't mint (with
  no ledger, past any copy, the one in view too) only when the points here hold
  every photo the day in view shows (`photo_points_hold_day`): the
  ledger's count says nothing about another node's copy, which can hold
  more. UNDOING A RE-MINT (`settle_revisions`): the copy
  that stood before stands again and the run's copies go behind it, and a
  copy of an undone run that arrives later lands behind the copy in view
  (`ingest_apply`: `undone_copy` → `Arriving::settle(…, true)`, or the
  revisioned branch) — or, no copy of the record being here yet, behind
  the base's id, so the base arriving later stands (`settle_revisions`
  does the same when only undone copies are here) — never let one
  supersede on arrival. `chatgpt`
  replaces per route (`openai` and `chatlog-chatgpt` copies compared with
  `openai::read_routes`) ONLY a transcript that holds turns off the branch
  it ended on (or in another order) and whose every turn is one of the
  export's (`transcript_verdict` against `every_turn_*`): a transcript from
  a later export, one with images the export names otherwise, or one that
  differs only in title is left (`other_export`). It puts "do not
  remember" records into the vault BEFORE the run through
  `label_private_on_reimport`, so their corrected copies land private (an
  undo doesn't take them out); `health` streams `export.xml` (from the zip
  in place, `apple_health::scan_reader`), leaves the day the export was
  made on, and replaces a day only when the export holds every tracker and
  every measure the stored day shows (`day_keeps` over `day_measures`:
  `body/body fat`, `heart/hrv`, `activity/min exercise`… one by one — a
  weight or a distance is one measure in any unit, since units are what
  the repair corrects; a sleep stage the corrected day leaves out is held
  when the export holds it from any tracker, `HealthReading::sleep_stages`
  — the night shown is one tracker's, so another's stages drop out).
- **Source and kind names in prompts and BRAIN.md go through
  `printable_name`** (`[a-z0-9_.-]{1,40}`): whoever ingests chooses them,
  and Ask's inventory sits in the system prompt. `source_lines` counts an
  unprintable one, never prints it. Dates there come only from an
  event_time that IS a date (`source_shares`' GLOB): the ingester sets it.
- **THE SUPERSESSION PATTERN (v47 — reuse this for any "append-only
  episode needs a fuller replacement" situation).** Episodes stay
  append-only in CONTENT; `superseded_by` is lifecycle METADATA (the
  scope-correction precedent). To replace an episode with a fuller
  version: (1) mint the replacement under a VERSIONED source_ref —
  `<base>#r2`, `<base>#r3` — so UNIQUE(source, source_ref) holds and the
  deterministic episode id (hash of source+ref) makes concurrent minting
  on two peers CONVERGE on the identical row; (2) the marking is
  receiver-side and derived purely from the ref (`ingest_apply` marks
  base + lower revisions `superseded_by = <new id>` whenever a
  revisioned episode lands; a base or lower revision arriving after a
  higher one lands behind the copy that stands — the highest in view or
  retired, `ingest_apply::standing_above`, unless that is a photo day's
  correction in view that doesn't hold it, which goes behind it
  (`ingest_apply::land_late`); not trips, whose revisions are
  fingerprints) — supersession therefore syncs with ZERO
  wire changes; (3) guard a re-mint with a SUPERSET check against a
  minted-ledger table (photo_day: count + keys-hash) so a node that
  hasn't synced the other source's data yet can never clobber a rich
  episode with a subset — and legacy episodes adopt via a canonical
  body line ("photos: N") rather than re-minting equals; (4) superseded
  rows keep content but are excluded from guarded read surfaces
  (every reader adds `superseded_by IS NULL` — the RETIREMENT invariant's
  test holds them to it; Browse, the forensic workbench, shows them only
  under "retired & replaced") and their location_points are deleted, the
  new revision re-indexing its own. Candidates for reuse:
  health_day absorbing a later fuller export, chapter re-mints.
- BRAIN.md regeneration must stay byte-stable for unchanged store contents
  (≤200 lines / ≤25KB); the self-model section renders the latest stored
  consolidation digest, never fresh LLM output.
- MCP keeps FIVE MEMORY TOOLS PLUS ONE FIXED COORDINATION SET (v79) PLUS
  `tasks` (v85) and, for a key with the grant, `ask`:
  search, fetch, traverse, recall, propose_memory, and inbox, send, board
  (every tool has a row in `mcp.rs::annotations`, every record read is in
  `MEMORY_READS`, which the key gates, the backstop and the taint rule
  read; `fetch` reads a memory it may not show as not found) — add
  detail levels and modes, never tools (search and recall both take
  `detail: summary|full`; summary is the default; an agent's `search` takes
  `in`, one of the live kinds switched on for it; inbox and board take
  `mode`). `agents/coordination_tests.rs` pins the names, the modes and
  which caller sees which.
- The system must run degraded-but-useful with NO LLM provider configured
  and with no embedding model present (search falls back to FTS-only).
- Embedding/LLM spend happens only in the consolidation cycle — never on the
  query path — with TWO user-invoked exceptions: `hearthloom query` / Ask
  (the RLM deep-query engine; every run traced in ask_log) and goal
  creation/restatement (decomposition + backlog scan — a deliberate act).
  **Ask is ALWAYS read-only, but it may SUGGEST write operations** via
  ```action fences rendered as buttons that PREFILL the Desk (task or
  goal) or a board post (a `plan`, posted only by the owner's click as the
  owner's entry); a human must complete every save — two-phase, per Jon 2026-07-09. LLM writes land
  as episodes/labels with mutations, never as silent edits (digest = episode
  source `consolidation`; extraction links role `mentioned`; classification
  updates scope with `scope_classified`). Sources `mbox` and
  `apple-health` are deliberately OUTSIDE the extraction allowlist
  (37k+ emails / numeric aggregates would burn months of budget; both
  adapters mint their entities structurally) — don't re-add them.
- Hybrid search fusion stays at low vector weight (RRF k=60, weight 0.05);
  the vector leg is recall backfill, not a ranker (the design log).
- **THE VAULT IS PER VIEWER (0.5.71, Jon).** An unlock belongs to the
  viewer that made it — `key:<id>`, `session:<digest>`, or `local` for the
  keyless caller of a node with no login — and only that viewer's reads
  see private; reads with no viewer (consolidation passes, sync) are
  locked. Request work that changes thread MUST use
  `crate::scoped::{spawn_blocking, spawn}`; plain `tokio::spawn` only for
  background work a request merely starts (it must not inherit anyone's
  unlock). A read that loses its viewer shows the locked view — it fails
  safe, but the owner then misses private data there. Caches keyed by
  vault state keep one slot per view (dashboard.rs `stats`). A locked
  viewer can move things INTO the vault but never out:
  `Store::relabel_keeps_private` on every relabel, and `update_note`
  refuses a vaulted note (importer refreshes excepted — they never change
  the label). Logout forgets the session's unlock.
- **A SETTING A PASS CLUSTERS BY IS SYNCED INPUT (2026-10-25,
  `visits.calendar_alone`).** Both nodes run the same passes over synced
  data, so a setting that changes what a pass mints must reach both — an
  operational-mirror envelope with its own stamp riding BOTH legs (push in
  sync.rs, the hub's GET /v1/sync/operational) — and the output must
  converge while the nodes still disagree: never let the setting shift
  refs that don't depend on it (the `c<n>` series), and sync any one-shot
  decision it triggers (the cleanup start). The profile card rides both
  legs too (`http.rs::profile_card_envelope` / `adopt_profile_card`): its
  addresses decide whose commits in an owned repository are the owner's.
  Known gaps: `ingest.device.scope` has no setter and doesn't sync;
  `llm_budget` rides the push leg only.
- **PROPOSALS CAN'T CHOOSE HOW THEY LAND (0.5.71).** Outside proposals
  (MCP `propose_memory`, `/v1/propose`) pass `outside_proposal`: their
  words and a kind from `PROPOSAL_KINDS`; provenance fields are the
  server's. Accepting lands source `memory`, trust `agent`; a
  virtual-source promotion keeps its provenance only when that source is
  registered; topic pages only from `agent:consolidation`. On
  `/v1/ingest`, a key that is neither the owner's nor a peer's can't use
  `OWNER_ONLY_SOURCES` and its `self` trust becomes `imported`.
- **The vault defaults LOCKED**: every server-side read path excludes
  `scope='private'` while locked (search/recall/dossier/traverse/ribbons/
  browse/stats/MCP/Ask; raw-sql via TEMP-VIEW shadowing in `read_query`,
  which refuses a `main` schema qualifier in any spelling SQLite reads —
  quoted, any case, comments or whitespace as SQLite's tokenizer reads it
  (a vertical tab within a run, a U+FEFF where a token would begin) before
  the dot — and ATTACH, either of which reaches the tables behind the
  views: `names_another_schema` — and every other table judged by its
  class through SQLite's authorizer: see "Raw SQL" below),
  with zero leakage (no "N hidden"). Ask history/detail (v9): an ask run
  while unlocked is flagged `ask_log.sensitive` and hides again while
  locked (its answer/transcript can quote private episodes). Persisted
  artifacts (BRAIN.md, daily
  digest) and cloud-LLM passes (classification, extraction) exclude
  private ALWAYS — vault open or not. Privacy rules relabel retroactively
  and at ingest (outranking all other scope inference); the classifier may
  never overwrite a private mark. New read queries MUST carry the guard
  (`Store::scope_guard`) — see `test_vault_locks_every_read_surface`.

## Full export (THE classification contract — never bypass it)

`GET /v1/export/*` builds one zip that can rebuild the whole system on a
fresh node: `manifest.json` + `hearthloom.db` (VACUUM INTO snapshot,
sessions stripped, the owner's login preserved) + `tables/*.json` (the
readable hierarchy) + `files/…` (raw/, notes/, config). Starting it
REQUIRES the vault unlocked (an export contains everything). Restore =
the wizard's "restoring from an export?" upload → stages
`hearthloom.db.incoming` + files, daemon exits, and
`export::apply_incoming_restore` swaps it in at next boot (fresh/empty
nodes only, previous db kept as a timestamped backup).

**A restore writes only what an export writes (0.5.100,
`export::restorable`).** Never a top-level dotfile (`.env` is read into
the environment at the next boot — a zip carrying one could switch a
hosted node's settings), never the db files, nor a SQLite side file
(`-wal`/`-shm`/`-journal`) at any depth — so the export reads a database
with a `-wal`/`-journal` beside it through SQLite (`export::write_file`,
read-only `VACUUM INTO`, side files left out; what SQLite can't read goes
in as it is, side files too, with a manifest warning) — nothing `DIR_CLASSES`
excludes (archives excepted), never `plugins/<n>/key` or
`plugins/<n>/secrets/`; names compare IGNORING CASE (a Mac's disk does);
`config/` comes back as `<name>.restored`, never read. On a HOSTED node
(`!unreviewed_install_allowed`) embers' `pkg/` stays out too, and `after_restore` (boot, before any
sidecar starts) takes the restored embers off the list — key revoked,
data and `plugin_kv` kept — until the registry installs them again.
`plugins::sidecar_start` launches only a plain relative path inside the
ember's own package (a restored db's manifest can say anything), and a
hosted node ignores an agent's `claude_path` (`claude_code::find_claude`).
The restore marker is written BEFORE the swap on purpose: a crash after
the swap must still unlist the embers (fail closed). A new
home-root entry that holds secrets or steers the node must be classified
`Excluded` so restore refuses it.

**The enshrined contract — new data CANNOT dodge the exporter:**
- Every DB table must be classified in
  `hearthloom-core/src/store/export_all.rs::TABLE_CLASSES` as Exported
  or Excluded(reason). `test_every_table_is_classified` walks
  sqlite_master and FAILS THE BUILD on an unclassified table — a
  migration that adds a table forces the author to decide, in code,
  with a reason.
- Every dir/file at the home root must be classified in
  `hearthloom-daemon/src/export.rs::DIR_CLASSES` — same test discipline
  (`test_known_home_entries_are_classified`); and at RUNTIME an
  unclassified directory is EXPORTED with a manifest warning, never
  silently dropped. A new integration that writes files under
  `~/.hearthloom/<anything>/` is therefore exported automatically.
- Secrets NEVER export: users' credential hash is the one deliberate
  exception (it's the owner's own — restore keeps their password);
  sessions/api_keys/.env/.env.sealed are excluded with reasons in code.
- Killswitch interaction (Jon 2026-07-18, supersedes allow_export
  gating): `/v1/export/*` and `/v1/vault` ALWAYS survive the killswitch
  — a user mid-shutdown or in a grace period can unlock and take their
  data; the killswitch screen carries the unlock→prepare→download path.
  `killswitch.allow_export` is stored but no longer gates anything.

## Raw SQL (the read classification — never bypass it)

`Store::read_query` / `read_query_public` (`/v1/sql`, Ask's `sql` and
`map`) read only what each table's class allows, enforced by SQLite's
authorizer while the query is prepared and run
(`hearthloom-core/src/store/raw_sql.rs`), never by reading the SQL text:
- Every DB table must be classified in `raw_sql.rs::RAW_SQL_CLASSES`
  (SQLite's own in `SQLITE_TABLES`) as **Filtered** (a shadow view in
  `VAULT_SHADOW_VIEWS` — while locked, and always for `read_query_public`,
  read only through it), **Open** (nothing private, nothing secret),
  **Vault** (private content or text that can quote it, no exact filter:
  only with the viewer's vault open, never for `read_query_public`;
  refused, naming the table, otherwise) or **Never** (credentials,
  secrets, sessions). Unsure → Vault. A virtual table's own tables
  (`<vtab>_<suffix>`: FTS5 `_content`/`_data`/…, vec0 `_chunks`/…) are
  Vault by rule (`internal_table_of`) — only those listed in
  `INDEX_TABLES` (what the modules make for this store's declarations)
  that SQLite also counts as shadow tables (`shadow` in `PRAGMA
  table_list`). The label alone isn't proof: SQLite gives it to any table
  with a suffix the module claims, made by the module or not (vec0 claims
  `_auxiliary`; vec_chunks has none). One that merely shares the prefix
  (vec0's `_vector_chunks00`, which vec0 doesn't claim), one with a
  claimed suffix the module didn't make, and a new index's tables until
  they are added to `INDEX_TABLES` need a class of their own. A table
  named like an allowed table function (`json_each`) is judged as a
  table, never as the function.
  `test_every_table_is_classified_for_raw_sql` FAILS THE BUILD on an
  unclassified table, a class naming no table, or an `INDEX_TABLES` name
  that is no virtual table's shadow table in a new store; until
  classified, the authorizer refuses it.
- SQL functions are allowed or refused by name (`FUNCTIONS` /
  `FUNCTIONS_REFUSED`, `test_every_sql_function_is_classified`); only the
  schema/version pragmas in `PRAGMAS` and the table functions in
  `TABLE_FUNCTIONS` run; transactions, ATTACH and writes never do.
- A shadow view reads its tables through a CTE whose name is drawn
  afresh per query (`ShadowViews`): the authorizer trusts a read as the
  view's only behind that name, so a query's CTE named like a view gains
  nothing. A new shadow view must name every table it reads as
  `main.<table>`, with no `;` in its body and comments only on lines of
  their own.

## Performance invariants (each encodes a fixed daemon-freeze — see
the design log 2026-07-08 post-mortem)

- **Traverse must be capped** (`traverse_top`, per-node strongest-first
  LIMIT): uncapped depth-2 over the full graph is 140s + a held store
  lock. HTTP defaults top=25; the constellation uses depth=2&top=12.
- **Never join two CTEs on computed columns at substrate scale** —
  SQLite nested-loops unindexed intermediates (timeline_notable took
  60s at a full-life window). Use window functions or correlated
  subqueries against indexed base tables — but never a per-row
  correlated AGGREGATE as an ORDER BY key over the whole substrate:
  semantic_pairs ranked 252k episodes by `(SELECT COUNT(*) …)` each —
  31s/cycle under the store lock (0.5.57 fix: GROUP BY the child table
  once, join the parent by primary key).
- **Never join episode_fts on episode_id equality** — FTS5 can't index
  it; that join is a full FTS scan per outer row (quadratic). Join
  `f.rowid = e.fts_rowid` (v12 pointer, set at insert) or use MATCH.
  The REVERSE direction (`FROM episode_fts MATCH … JOIN episodes ON
  e.fts_rowid = f.rowid`) needs `idx_episodes_fts_rowid` (v45) — it was
  missing for a year of migrations and a friend-connect probe (q=hello,
  thousands of FTS matches × a 252k-row episodes scan each) ground a
  hosted tenant into a full wedge on 2026-07-28. Friend-surface
  handlers (network_search/network_fetch) are spawn_blocking'd — remote
  callers' timed-out retries must never stack grinders on runtime
  workers. The main search (`search.rs::run_match`) joins this way too,
  and selects `e.id`: reading `episode_id` from the FTS table reads each
  match's whole stored row, body included (an MCP ask's search ran 89 s
  on a 1-CPU hosted node, 2026-12-30).
- **A TIMEOUT AROUND `spawn_blocking` DOESN'T STOP THE QUERY** — it stops
  the wait, while the statement runs on with the store locked. Work with
  a time limit sets a query deadline on its own thread
  (`store::enter_query_deadline`: Ask lookups in `rlm::run_tool_bounded`,
  the MCP memory reads in `mcp::call_tool`), and statements that can run
  long go through `deadline::bounded` (the guarded raw SQL) or
  `Store::bounded_read` (search, vectors, recall, traverse, the notes
  search: reads only). A further leg that runs out of time keeps what was
  already found (`unless_out_of_time`).
  Wrap only the long read, never a cleanup statement or a transaction's
  rollback: cut off, it would leave its state on the shared connection.
  Never hold the guard across an `.await`: it is the thread's.
- **Any loop that repeatedly takes the store lock must sleep ≥40ms
  between batches AND keep each hold short** (embedding backfill, bulk
  applies, source refresh): HTTP handlers block on the lock inline on
  runtime workers, so one long hold parks every worker. The store mutex
  is a parking_lot **FairMutex** since 0.5.6 (FIFO handoff — a grinding
  pass queues behind waiting handlers on re-acquire; the old unfair std
  mutex let the grinder re-win every release and a 1-vCPU tenant 502'd
  through its whole boot cycle). Fairness fixes ordering, NOT hold
  length — a single monster query still freezes everything for its
  duration.
- **THE HANDLER CONTRACT (2026-07-19, the /v1/stats wedge):** a heavy
  read handler must (a) run its store work via `spawn_blocking` and
  (b) cache if anything polls it (galaxy 10min, stats 60s — keyed by
  vault state). A synchronous monster query on a runtime worker is
  uncancellable (client disconnect can't interrupt rusqlite), holds
  the store lock for its whole duration, and eats one of only four
  workers; the store gate bounds how many requests PARK, not how long
  one GRINDS. The monitor loop's per-tick store touches are
  spawn_blocking'd for the same reason (it was the third eaten worker
  in every wedge). Diagnosis recipe that found it: `eu-stack -p <pid>`
  in the machine + `addr2line -f -C -e <binary> <hex offsets>`
  (offset = addr − first-map base from /proc/<pid>/maps) names the
  exact function every thread is stuck in — evidence, not suspicion.
- **A polled endpoint needs single-flight AND stale-while-revalidate,
  not just a TTL** (2026-10-06, the laptop "clearing the desk…" freeze):
  /v1/stats had a 60s cache and ran on the blocking pool, and still
  wedged the node — on a cold page cache one compute took 26s and every
  poll during it started ANOTHER, each holding the store lock in turn.
  The pattern in `dashboard.rs::stats` is the template: one compute at a
  time, serve the last value while refreshing in the background, never
  serve a value across a vault-state change. And never ask for N
  GROUP BYs of the same big table when one scan can feed them all
  (`Store::episode_composition`).
- **NEVER touch a network/userspace mount on a thread of the daemon**
  (2026-10-07): a wedged mount (stale NFS, dead FUSE) blocks the thread
  in the kernel uninterruptibly, and a process holding such a thread
  cannot even EXIT — the daemon hung in exit, kept :43278, and launchd
  could not replace it until a reboot. Liveness goes through
  `virtual_source::mount_alive` (a child-process probe with a deadline,
  failures cached 30s) BEFORE any read, and every Ask tool goes through
  `rlm::run_tool_bounded` (blocking pool + 40s timeout), never
  `run_tool` inline. Known gap: a mount that dies MID-read still strands
  a pool thread; moving virtual-source I/O wholly out of process is the
  real fix.
- **No consolidation pass may run >100ms between awaits on a runtime
  thread** (THE PASS CONTRACT, consolidate.rs top comment, 2026-07-19):
  pure store+CPU passes are spawn_blocking'd WHOLE and still batch
  their lock holds small (the refresh_local_sources pattern); on a
  1-vCPU tenant a single long hold parks every worker, the tokio IO
  driver goes unpolled, and the node 502s while "working". Every pass
  logs its elapsed time (PassClock) — read one cycle's log to name a
  hog, never guess. IN-lists over sync backlogs must chunk ≤500 ids
  (SQLite's 32766-variable cap; a 48k-episode delivery aborted every
  tenant consolidation cycle in run_intents before this).
- **Deploy builds MUST be `--target aarch64-apple-darwin`** — the
  default toolchain host is x86_64 (Rosetta): everything runs ~5-30x
  slower and tract loses AMX.

## Environment gotchas

- **TCC/Full Disk Access is per-app** and only affects newly launched
  processes; a shell started by another tool may not have it.
  The daemon does — use `/v1/ingest/local` (the CLI falls back automatically),
  or the inbox drop folder.
- Secrets live in `~/.hearthloom/.env.sealed` (sealed 2026-08-13:
  ChaCha20-Poly1305, master key in the login keychain service
  `hearthloom-master-key` — core secrets.rs). The daemon decrypts in
  memory at boot; there is NO plaintext .env anymore.
- **Throwaway ("smoke") daemons**: `HEARTHLOOM_HOME=<scratch dir>
  HEARTHLOOM_PORT=<free port> HEARTHLOOM_MASTER_KEY=<anything>
  target/debug/hearthloom daemon run` (the master key keeps it off the
  owner's Keychain entry). Its first source refresh imports THIS Mac's
  local sources (Claude Code sessions, Chrome history) into the scratch
  home — delete the home when done. For a
  real model, copy `~/.hearthloom/.env.sealed` into that home (the
  keychain master key opens it) AND set `HEARTHLOOM_LLM=anthropic` —
  without the latter the provider is `none`. A fresh node is open (no
  login) until `POST /v1/auth/bootstrap {email,password}`; test auth
  behaviour AFTER bootstrapping, never on an open node. Check a port is
  free before using it (`lsof -iTCP:<port>`). In zsh never name a
  shell variable `GID`/`UID` (read-only specials).
- **Throwaway daemons and embers:** on a Mac a test daemon that
  installs an ember with a launch entry writes a REAL LaunchAgent
  (`~/Library/LaunchAgents/com.hearthloom.plugin.<name>.plist`) unless
  started with `HEARTHLOOM_SIDECAR_BACKEND=supervisor`. Always set it
  for smoke tests; if you forget, `launchctl unload` + delete the plist.
- `POST /v1/sql` takes `{"query": …}` (not `sql`); it is vault-shadowed.
- Shell working directory persists between Bash calls — `cd` back to the
  repo; cargo/node may need to be added to
  PATH in fresh shells.
