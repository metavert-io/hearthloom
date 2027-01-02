//! The hearthloom CLI. All reads and writes go through the daemon's HTTP
//! API (spawned on demand); the only in-process work is adapter parsing
//! and pretty-printing.

mod accounts;
mod agent_memory;
mod agent_work;
mod bench;
mod calendar;
mod channels;
mod charters;
mod clearance;
mod client;
mod connections;
mod coordinate;
mod embers;
mod eval;
mod mail;
mod messages;
mod mine;
mod ops;
mod orders;
mod publish;
mod recipes;
mod registry;
mod repair;
mod sees;
mod supervision;
mod tools;

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use serde_json::{json, Value};

use client::Client;
use hearthloom_core::Home;

#[derive(Parser)]
#[command(
    name = "hearthloom",
    version,
    about = "A local-first personal second brain"
)]
struct Cli {
    /// Target another node, e.g. https://brain.example.com
    /// (remote targets are never auto-spawned).
    #[arg(long, global = true)]
    url: Option<String>,
    /// Machine-readable JSON output where supported.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Your mail: what waits on you, your mail rules, how new mail is sorted.
    Mail {
        #[command(subcommand)]
        command: Option<MailCmd>,
    },
    /// Sources that are yours: a repository's commits by your own
    /// addresses, or a publication's posts, count as your own words (Ask's
    /// friend gate and the agents' taint rule).
    Mine {
        #[command(subcommand)]
        command: Option<MineCmd>,
    },
    /// Google Calendar (free/busy only): set up, connect, your working
    /// hours, and when you're free — what reply drafts offer for a time.
    Calendar {
        #[command(subcommand)]
        command: Option<CalendarCmd>,
    },
    /// Agents: the Claude accounts Claude Code agents run on.
    Agents {
        #[command(subcommand)]
        command: AgentsCmd,
    },
    /// Standing orders: work an agent does on a schedule or a trigger
    /// without being asked each time — or, kept as a procedure, a script
    /// Hearthloom runs only at the commit you approved. Every run is
    /// governed like any agent task. Changes need the vault unlocked.
    Orders {
        #[command(subcommand)]
        command: Option<OrdersCmd>,
    },
    /// Connected apps: ChatGPT, Claude, Claude Code, Codex or another MCP
    /// client as one of your agents — Hearthloom never runs it; it calls
    /// in with its own key, which reaches only /mcp and reads what its
    /// clearance allows (never the vault). Adding one or replacing its key
    /// needs the vault unlocked; the key is printed once.
    Connections {
        #[command(subcommand)]
        command: Option<ConnectionsCmd>,
    },
    /// Messaging channels: send what your agents tell you to your own Slack,
    /// from one node, to a place only you read. Tokens are typed or piped
    /// in, never arguments. Connecting and changing need the vault unlocked;
    /// pause, unpair and disconnect don't.
    Channels {
        #[command(subcommand)]
        command: Option<channels::Cmd>,
    },
    /// Messages between your agents and you: list them (the default), read
    /// a thread, acknowledge one sent to you, or send on / refuse one your
    /// agent settings held for your OK. Agents talk only through Hearthloom,
    /// and only to whom their talk list names.
    Inbox {
        #[command(subcommand)]
        command: Option<InboxCmd>,
        /// Only this agent's messages (its name or id), or `owner`'s.
        #[arg(long)]
        agent: Option<String>,
        /// Only those waiting for your OK.
        #[arg(long)]
        held: bool,
    },
    /// Message one of your agents (your own words).
    Send {
        /// The agent's name or id.
        to: String,
        text: Vec<String>,
        /// Answer in this thread.
        #[arg(long)]
        thread: Option<String>,
        /// This settles the thread: it is filed in your record.
        #[arg(long)]
        settles: bool,
    },
    /// Boards: shared notes, one compartment each, where agents add entries
    /// (each with its writer) and you read and write like any note.
    Board {
        #[command(subcommand)]
        command: Option<BoardCmd>,
    },
    /// Sign in to a node and keep a CLI key (keychain-stored).
    Auth {
        #[command(subcommand)]
        command: AuthCmd,
    },
    /// Query-path latency (P50/P95) over the live HTTP surface — the
    /// regression guard on "retrieval is the product".
    Bench {
        /// Measured iterations per endpoint (default 20).
        #[arg(long)]
        iterations: Option<usize>,
    },
    /// Shell completions (bash|zsh|fish) to stdout.
    Completions { shell: String },
    /// Run a consolidation cycle now (embeddings backfill, intents,
    /// BRAIN.md refresh).
    Consolidate,
    /// Run or inspect the daemon (the sole writer of the store).
    Daemon {
        #[command(subcommand)]
        command: DaemonCmd,
    },
    /// Diagnostics — every wedge we've ever debugged, as checks.
    Doctor,
    /// Embers: search/install from a registry (--registry, `public`, or HEARTHLOOM_EMBER_REGISTRY) + dev tools.
    Ember {
        #[command(subcommand)]
        command: EmberCmd,
    },
    /// Entity dossier: attributes, relations, cited episodes.
    Entity { name: Vec<String> },
    /// Run an eval suite against your own record. Suites are your data and
    /// live in ~/.hearthloom/eval/ (`personal-eval.yaml` by default; the
    /// first run copies an example there). `--ask` runs `ask-eval.yaml`
    /// through the full Ask engine instead — real LLM tokens; reports
    /// rounds, tokens, cost and latency per question.
    Eval {
        /// A suite file to run instead of the one in ~/.hearthloom/eval/.
        file: Option<PathBuf>,
        #[arg(long)]
        ask: bool,
        /// Run ~/.hearthloom/eval/<SUITE>.yaml (e.g. a private set kept apart).
        #[arg(long)]
        suite: Option<String>,
        /// With --ask: run only these question ids (comma-separated).
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
    },
    /// Change feed: mutations after a cursor.
    Events {
        #[arg(long, default_value_t = 0)]
        since: i64,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// Full export to a zip (requires the vault unlocked).
    Export {
        /// Output path (default: hearthloom-export-<ts>.zip)
        out: Option<PathBuf>,
        /// Also the mail archives this node holds (often tens of GB).
        #[arg(long)]
        with_archives: bool,
    },
    /// Manage identities: many emails/handles, one human (or org/project).
    Identity {
        #[command(subcommand)]
        command: IdentityCmd,
    },
    /// Regenerate ~/.hearthloom/BRAIN.md.
    Index,
    /// Ingest a source into the episode log.
    Ingest {
        #[command(subcommand)]
        source: IngestCmd,
    },
    /// Create ~/.hearthloom (db, raw content dir, config). Asks nothing.
    Init,
    /// Standing queries checked by the consolidation cycle.
    Intent {
        #[command(subcommand)]
        command: IntentCmd,
    },
    /// API keys: mint, list, revoke.
    Key {
        #[command(subcommand)]
        command: KeyCmd,
    },
    /// Tail the daemon log (ANSI-stripped).
    Logs {
        #[arg(short, long)]
        follow: bool,
    },
    /// Notes from the shell ($EDITOR flow).
    Note {
        #[command(subcommand)]
        command: NoteCmd,
    },
    /// Ring the dashboard bell (for scripts and cron jobs).
    Notify { title: String, body: Option<String> },
    /// The live Gmail watch on this node: status, or turn it on/off and set
    /// how often it catches up (new mail arrives within seconds either way).
    Gmail {
        #[command(subcommand)]
        cmd: Option<GmailCmd>,
    },
    /// Print one memory, whole: a report, a mail, a session (its id, ep_…).
    #[command(name = "show")]
    ShowMemory { id: String },
    /// How a memory got here: who wrote it, on which of your nodes, the
    /// route it took, and the agent task (what it read) when an agent did.
    Provenance { id: String },
    /// Hybrid peer sync: pairing status, cursors, last outcome.
    Peer {
        #[command(subcommand)]
        cmd: PeerCmd,
    },
    /// Review agent-proposed memories (the human gate).
    Quarantine {
        #[command(subcommand)]
        command: QuarantineCmd,
    },
    /// Deep query: an LLM iterates over the brain's tools and returns a
    /// cited synthesis (spends tokens — the one query-path exception).
    Query {
        question: Vec<String>,
        /// Show the tool-call transcript.
        #[arg(long)]
        verbose: bool,
    },
    /// Repair memories an earlier version stored wrongly: a corrected copy
    /// takes each one's place (owner only, vault unlocked). A dry run —
    /// counts, episode ids and short reasons — unless --apply; `undo` puts
    /// a run's memories back.
    Repair {
        /// Apply even while one of your nodes runs a version that doesn't
        /// know repairs (there the corrected copy shows beside the original
        /// until it is upgraded).
        #[arg(long, global = true)]
        allow_older_nodes: bool,
        #[command(subcommand)]
        command: RepairCmd,
    },
    /// Recall a day (--on), a span (--from/--to), or an entity's episodes.
    Recall {
        #[arg(long)]
        on: Option<String>,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        entity: Option<String>,
    },
    /// Correct a scope label (work|personal|family|health|private).
    Scope {
        /// Entity name (e.g. "orrery"), or a source with --by-source.
        target: String,
        scope: String,
        /// For Projects: also relabel episodes citing it as their repo.
        #[arg(long)]
        cascade: bool,
        /// Treat target as an episode source (e.g. chatlog-claude) and
        /// relabel all of its episodes.
        #[arg(long)]
        by_source: bool,
    },
    /// Full-text search over episodes.
    Search {
        query: Vec<String>,
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    /// Virtual sources: data kept at origin, queried at need, promoted on demand.
    Source {
        #[command(subcommand)]
        command: SourceCmd,
    },
    /// One screen: version, record size, vault, thinking, peer.
    Status,
    /// Your nodes (this machine, the cloud, any others) and their roles;
    /// with flags, change THIS node: its name, whether it does the paid
    /// thinking, whether it imports its own machine's files.
    Node {
        /// What to call this node ("Mac mini").
        #[arg(long)]
        name: Option<String>,
        /// on | off | auto (one live auto node thinks at a time).
        #[arg(long)]
        thinking: Option<String>,
        /// on | off: import this machine's Claude Code sessions, Chrome
        /// history, Photos and known repos (agents' runs never are).
        #[arg(long)]
        imports: Option<String>,
        /// keep | no | auto: whether this node keeps your mail archives
        /// (auto: the always-on node with the most room does; a second
        /// `keep` node holds a second copy).
        #[arg(long)]
        archives: Option<String>,
    },
    /// Peer sync: status, or `--now` to force a cycle.
    Sync {
        /// Run a sync cycle right now.
        #[arg(long)]
        now: bool,
        /// With --now: a full (non-incremental) pass.
        #[arg(long)]
        full: bool,
    },
    /// Upgrade the hearthloom host binary to the latest official build.
    Upgrade {
        /// Report the available version; change nothing.
        #[arg(long)]
        check: bool,
    },
    /// Tasks from the shell (the Desk's quick capture).
    Task {
        #[command(subcommand)]
        command: TaskCmd,
    },
    /// The vault: status, unlock (minutes), lock.
    Vault {
        action: Option<String>,
        #[arg(long)]
        minutes: Option<u32>,
    },
    /// Operator secrets in ~/.hearthloom/.env(.sealed) — set reads the
    /// VALUE from stdin (the bootstrap.sh discipline: never argv, never
    /// shell history). The daemon picks changes up on its next restart.
    Secret {
        #[command(subcommand)]
        command: SecretCmd,
    },
}

#[derive(Subcommand)]
enum SecretCmd {
    /// Set KEY to the value read from stdin (e.g. `printf '%s' "$V" | hearthloom secret set SENTRY_DSN`).
    Set { key: String },
    /// List configured secret NAMES (never values).
    List,
}

#[derive(Subcommand)]
enum AuthCmd {
    /// Password sign-in; mints + stores a CLI key for this node. A hosted
    /// node you open from its host's page has no password of yours: use
    /// --key.
    Login {
        #[arg(long)]
        email: Option<String>,
        /// Keep an admin key you made on the node's API keys page instead. It
        /// asks for it, or reads it from stdin.
        #[arg(long, conflicts_with = "email")]
        key: bool,
    },
    /// Can this shell reach the node?
    Status,
    /// Forget (and revoke) this node's CLI key.
    Logout,
    /// This machine's node has no login yet: print its one-time setup code
    /// (the first login asks for it).
    SetupCode,
}

#[derive(Subcommand)]
enum TaskCmd {
    /// Add a task: one short line (#tags and @[mentions] work like the Desk),
    /// and a note for everything longer.
    Add {
        #[arg(required = true)]
        description: Vec<String>,
        #[command(flatten)]
        note: NoteWords,
    },
    /// Suggest work for one of your agents, as a program would: it waits
    /// for you under "Needs your decision" and nothing runs before you start
    /// it. To hand work over yourself, use `task give`.
    Propose {
        /// What should be done, in one short line.
        #[arg(required = true)]
        line: Vec<String>,
        /// The agent it is for, by name (left out: you choose).
        #[arg(long = "for", default_value = "")]
        agent: String,
        #[command(flatten)]
        note: NoteWords,
        /// What done means.
        #[arg(long, default_value = "")]
        done_when: String,
        /// The name shown as who suggests it.
        #[arg(long, default_value = "the command line")]
        from: String,
    },
    /// The to-do list by whose turn it is: yours, with your agents, and
    /// agents' own (tasks they made, and what they are settling between
    /// themselves). A flag shows one part.
    List {
        /// Only what is yours to do.
        #[arg(long, conflicts_with_all = ["with_agents", "agents_own"])]
        mine: bool,
        /// Only what an agent has, and how it stands.
        #[arg(long, conflicts_with = "agents_own")]
        with_agents: bool,
        /// Only agents' own: the tasks they made for themselves, each other
        /// or to propose to you, and what they are settling.
        #[arg(long)]
        agents_own: bool,
    },
    /// One task: its note, who has it, how it stands and what the agent said.
    Show { id: String },
    /// Change a task's line or its note.
    Edit {
        id: String,
        /// The task, in one short line.
        #[arg(long)]
        line: Option<String>,
        #[command(flatten)]
        note: NoteWords,
        /// Take its note off.
        #[arg(long, conflicts_with_all = ["note", "note_file"])]
        no_note: bool,
    },
    /// Tick a task off.
    Done { id: String },
    /// Put a finished task back on your list.
    Reopen { id: String },
    /// Take a task back from an agent; a run under way is stopped. One an
    /// agent made becomes yours, on your list.
    TakeBack { id: String },
    /// Dismiss a task an agent made; a run under way on it is stopped.
    Dismiss { id: String },
    /// Give a task to one of your agents, or let AI choose the agent. With neither
    /// --to nor --ask it goes where the last one went. The agent's own rules
    /// apply, so it may wait for your OK. The task's note goes along, unless
    /// it is in your vault; one you didn't write waits for your OK.
    Give {
        /// The task's id (`hearthloom task list`).
        id: String,
        /// An agent's name or id.
        #[arg(long, conflicts_with = "ask")]
        to: Option<String>,
        /// Let AI choose the agent (Ask picks one).
        #[arg(long)]
        ask: bool,
        /// What to do, in your words (default: the task's text).
        #[arg(long)]
        say: Option<String>,
        /// Leave the task's note out.
        #[arg(long)]
        no_note: bool,
        /// What done means; with --decides file, the file it must leave.
        #[arg(long, default_value = "")]
        done_when: String,
        /// Who says it's done.
        #[arg(long, value_parser = ["agent", "me", "file"], default_value = "agent")]
        decides: String,
    },
}

/// The note of a task, as it is given to a command.
#[derive(clap::Args)]
struct NoteWords {
    /// Its note: everything longer than a line ("-" reads it from stdin).
    #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
    note: Option<String>,
    /// Its note, from a file ("-" reads it from stdin).
    #[arg(long, value_name = "PATH", conflicts_with = "note")]
    note_file: Option<PathBuf>,
}

impl NoteWords {
    fn read(self) -> Result<Option<String>> {
        let from_stdin = || -> Result<String> {
            use std::io::Read;
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text)?;
            Ok(text)
        };
        Ok(match (self.note, self.note_file) {
            (Some(text), _) if text != "-" => Some(text),
            (None, None) => None,
            (None, Some(path)) if path.as_os_str() != "-" => Some(
                std::fs::read_to_string(&path)
                    .with_context(|| format!("reading {}", path.display()))?,
            ),
            _ => Some(from_stdin()?),
        })
    }
}

#[derive(Subcommand)]
enum NoteCmd {
    /// New note in $EDITOR.
    New {
        #[arg(long)]
        title: Option<String>,
    },
    /// Recent notes.
    List,
}

#[derive(Subcommand)]
enum KeyCmd {
    /// Mint a key (prints the secret ONCE).
    Mint {
        name: String,
        /// e.g. --scopes read,notify
        #[arg(long, value_delimiter = ',')]
        scopes: Vec<String>,
    },
    List,
    Revoke {
        id: String,
    },
}

#[derive(Subcommand)]
enum RepairCmd {
    /// Mail stored still encoded (an encoded subject or name, a base64 or
    /// quoted-printable body, raw MIME parts): read again from this node's
    /// archives and decoded. A message no local archive holds is listed
    /// and left.
    Mail {
        /// Replace them (default: a dry run that changes nothing).
        #[arg(long, conflicts_with = "dry_run")]
        apply: bool,
        /// List what would change (the default).
        #[arg(long)]
        dry_run: bool,
    },
    /// Calendar events stored with text the current importer reads
    /// otherwise (an alarm's attendee or description taken in), and
    /// occurrences not stored yet, from these .ics files.
    Calendar {
        /// A calendar file (repeat for more).
        #[arg(long = "file", required = true)]
        files: Vec<PathBuf>,
        #[arg(long, conflicts_with = "dry_run")]
        apply: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// ChatGPT conversations read again from an export (a folder or zip
    /// with conversations.json or conversations-NNN.json): a stored
    /// conversation whose transcript differs (abandoned branches mixed in)
    /// is replaced, one flagged "do not remember" ends private. Reads the
    /// export on this machine.
    Chatgpt {
        /// The export: a folder or a zip.
        #[arg(long)]
        export: PathBuf,
        #[arg(long, conflicts_with = "dry_run")]
        apply: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// Apple Health day summaries and workouts read again from an export
    /// (export.zip, its export.xml, or the folder holding it): one whose
    /// text differs is replaced. Days and workouts the export doesn't
    /// cover are listed and left. Reads the export on this machine.
    Health {
        /// The export: export.zip, export.xml, or its folder.
        #[arg(long)]
        export: PathBuf,
        #[arg(long, conflicts_with = "dry_run")]
        apply: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// Chrome days, iMessage chat-days and Claude Code sessions an earlier
    /// version stored under an unversioned ref, re-minted from their stored
    /// text as copies named by what they hold, so every node shows the
    /// fullest. Each re-mint is a new episode on every node; your other
    /// nodes re-mint their own copies when the run reaches them.
    Copies {
        #[arg(long, conflicts_with = "dry_run")]
        apply: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// Photo days minted while photos were stored twice (an inflated
    /// count): re-minted when the photos stored here cover every one the
    /// day shows; a day showing photos this node doesn't hold is left.
    PhotoDays {
        #[arg(long, conflicts_with = "dry_run")]
        apply: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// The repair runs, newest first.
    List,
    /// Undo a run: the memories it replaced are back in view here and on
    /// your other nodes (at their next sync). What it added stays. It
    /// can't be taken back — the same corrections aren't made again — so
    /// it only explains itself unless --yes.
    Undo {
        run: String,
        /// Undo it.
        #[arg(long)]
        yes: bool,
    },
}

/// What an order is (`add`) or what changes (`edit`).
#[derive(clap::Args, Default)]
struct OrderFlags {
    /// The agent that carries it out (its id or name).
    #[arg(long)]
    agent: Option<String>,
    /// A short name, like daily-digest.
    #[arg(long)]
    name: Option<String>,
    /// What the order is for, in your words.
    #[arg(long)]
    objective: Option<String>,
    /// What to report when a run finishes.
    #[arg(long)]
    report: Option<String>,
    /// Every day at HH:MM (in --tz; this machine's zone by default).
    #[arg(long)]
    daily: Option<String>,
    /// Every week: DAY@HH:MM, like mon@09:00.
    #[arg(long)]
    weekly: Option<String>,
    /// Every N hours (1–168).
    #[arg(long = "every-hours")]
    every_hours: Option<u32>,
    /// The time zone of --daily/--weekly, like Europe/Paris or UTC.
    #[arg(long)]
    tz: Option<String>,
    /// (edit) Drop its schedule.
    #[arg(long = "no-schedule")]
    no_schedule: bool,
    /// Start a run when new memories of this source arrive.
    #[arg(long = "on-episode")]
    on_episode: Option<String>,
    /// …only memories of this kind.
    #[arg(long = "episode-kind")]
    episode_kind: Option<String>,
    /// Start a run on a notification from this origin (like plugin:scanner).
    #[arg(long = "on-notification")]
    on_notification: Option<String>,
    /// …only one whose key starts with this.
    #[arg(long = "key-prefix")]
    key_prefix: Option<String>,
    /// Start a run on a bus topic this node publishes (like mail.matched).
    #[arg(long = "on-topic")]
    on_topic: Option<String>,
    /// A trigger fires at most once in this many minutes (default 60).
    #[arg(long = "at-most-every")]
    at_most_every: Option<u32>,
    /// (edit) Drop its trigger.
    #[arg(long = "no-trigger")]
    no_trigger: bool,
    /// Keep it as a procedure: this executable script in the agent's
    /// working folder (approve a commit of it before it runs).
    #[arg(long)]
    procedure: Option<String>,
    /// A procedure run's time limit in seconds (default 300).
    #[arg(long)]
    timeout: Option<u64>,
    /// (edit) Stop keeping it as a procedure.
    #[arg(long = "no-procedure")]
    no_procedure: bool,
    /// Comma-separated kinds of action an agent run needs (default read).
    #[arg(long)]
    needs: Option<String>,
    /// (add) Make it paused.
    #[arg(long)]
    paused: bool,
}

impl OrderFlags {
    fn spec(self: Box<Self>) -> orders::Spec {
        orders::Spec {
            agent: self.agent,
            name: self.name,
            objective: self.objective,
            report: self.report,
            daily: self.daily,
            weekly: self.weekly,
            every_hours: self.every_hours,
            tz: self.tz,
            no_schedule: self.no_schedule,
            on_episode: self.on_episode,
            episode_kind: self.episode_kind,
            on_notification: self.on_notification,
            key_prefix: self.key_prefix,
            on_topic: self.on_topic,
            at_most_every: self.at_most_every,
            no_trigger: self.no_trigger,
            procedure: self.procedure,
            timeout: self.timeout,
            no_procedure: self.no_procedure,
            needs: self.needs,
            paused: self.paused,
        }
    }
}

#[derive(Subcommand)]
enum ConnectionsCmd {
    /// Every connected app: what it reads, Ask, last used (the default).
    List,
    /// One connected app, and how to set it up.
    Show { agent: String },
    /// What it can see beside its memories, and switch it: --on
    /// notes,agents --off usage. Changing it needs the vault unlocked.
    Sees {
        agent: String,
        #[command(flatten)]
        switches: sees::Switches,
    },
    /// The newest few things of each kind it would get now (needs the vault
    /// unlocked; nothing in the vault is in it).
    Preview { agent: String },
    /// Connect an app: makes its agent and its key (printed once) — or,
    /// for an app that signs in with OAuth (ChatGPT; Claude by default on a
    /// node with a public https address), its OAuth client (the secret
    /// printed once).
    Add {
        name: String,
        /// chatgpt | claude | claude_code | codex | other
        #[arg(long)]
        client: String,
        /// What it can see: all (everything but the vault) |
        /// everything_but_health (the same but health — the suggestion for
        /// a general assistant) | compartments (with --compartments) | none.
        /// The last two turn on no notes, tasks, agents, sources or usage:
        /// name them with --on. The first two turn on all: --off leaves
        /// some out.
        #[arg(long, default_value = "everything_but_health")]
        reach: String,
        /// area:<area>,source:<name>,project:<Project name> (implies
        /// --reach compartments).
        #[arg(long)]
        compartments: Option<String>,
        #[command(flatten)]
        switches: sees::Switches,
        /// What it is for (its charter's role).
        #[arg(long)]
        role: Option<String>,
        /// Let it ask Hearthloom's Ask, within what it may read.
        #[arg(long)]
        ask: bool,
        #[arg(long)]
        asks_per_day: Option<u32>,
        /// Let it propose memories, and suggest work for your agents (each
        /// waits for your yes).
        #[arg(long)]
        may_propose: bool,
        /// How it signs in: oauth | key (left out: ChatGPT and, where OAuth
        /// is on, Claude use OAuth; the others the key).
        #[arg(long)]
        sign_in: Option<String>,
        /// `--client other --sign-in oauth`: the one exact https address
        /// its sign-ins return to.
        #[arg(long)]
        redirect_uri: Option<String>,
    },
    /// Replace its key (printed once; the old one stops at once). An OAuth
    /// connection keeps its client and signs in again.
    Key {
        agent: String,
        #[arg(long)]
        ask: Option<bool>,
        #[arg(long)]
        asks_per_day: Option<u32>,
        #[arg(long)]
        may_propose: Option<bool>,
        /// An OAuth connection: a new client ID and secret (printed once)
        /// in place of the old ones — for when the secret got out.
        #[arg(long)]
        new_client: bool,
    },
    /// Revoke it: its key taken away and the agent stopped (its history
    /// stays).
    Revoke {
        agent: String,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum OrdersCmd {
    /// Every order: its state, last run and next run (the default).
    List,
    /// One order in full: its runs, and its procedure's status.
    Show {
        order: String,
    },
    /// Make an order (the vault must be unlocked).
    Add {
        #[command(flatten)]
        flags: Box<OrderFlags>,
    },
    /// Change an order: only what the flags name.
    Edit {
        order: String,
        #[command(flatten)]
        flags: Box<OrderFlags>,
    },
    /// Stop it running (it keeps its place; resume picks up the latest slot).
    Pause {
        order: String,
    },
    Resume {
        order: String,
    },
    /// One run now, decided like any other.
    #[command(name = "run-now")]
    RunNow {
        order: String,
    },
    /// Show what the procedure's new commit changes (files and lines), and
    /// with --yes approve it — until then a changed procedure doesn't run.
    #[command(name = "approve-procedure")]
    ApproveProcedure {
        order: String,
        /// The commit you reviewed (default: the folder's current one).
        #[arg(long)]
        commit: Option<String>,
        #[arg(long)]
        yes: bool,
    },
    /// Say what the procedure works on changed: its agent is asked to
    /// check it (and fix it on a branch, for your approval).
    #[command(name = "inputs-changed")]
    InputsChanged {
        order: String,
    },
    /// Delete an order on every node (its runs stay, as history).
    #[command(alias = "remove")]
    Rm {
        order: String,
        #[arg(long)]
        yes: bool,
    },
    /// Give an order acceptance checks for its runs from now on (each run
    /// keeps the ones it was made with): `--check "file report.md"`,
    /// `--check "owner Did it cover every advisory?"`; `--clear` drops them.
    Checks {
        order: String,
        #[arg(long = "check")]
        checks: Vec<String>,
        #[arg(long)]
        clear: bool,
    },
}

#[derive(Subcommand)]
enum InboxCmd {
    /// A message and its thread (marks one sent to you read).
    Read { id: String },
    /// Acknowledge a message sent to you.
    #[command(alias = "acknowledge")]
    Ack { id: String },
    /// Send on a message your agent settings held for your OK.
    Approve { id: String },
    /// Refuse a held message.
    Refuse { id: String },
}

#[derive(Subcommand)]
enum BoardCmd {
    /// Every board (the default).
    List,
    /// A board: its text, its newest entries with their writers, which
    /// agents see it.
    Show {
        name: String,
        /// The page of entries written before this one (the id it names
        /// under "earlier entries").
        #[arg(long)]
        before: Option<String>,
    },
    /// Make a board belonging to one compartment (area:<area>,
    /// source:<name> or project:<Project name>).
    New {
        name: String,
        #[arg(long)]
        compartment: String,
        #[arg(long)]
        title: Option<String>,
        /// Its life area when the compartment isn't one (default personal).
        #[arg(long)]
        scope: Option<String>,
        /// Its opening text (your words).
        #[arg(long)]
        text: Option<String>,
    },
    /// Add an entry (or, with --section, set a section's text).
    Add {
        name: String,
        text: Vec<String>,
        #[arg(long)]
        section: Option<String>,
    },
    /// approve | refuse a held entry; posted | dismissed a proposed post.
    Decide { entry: String, action: String },
    /// File the board's log in your record as the agents' words, then empty
    /// it (each section's current text stays).
    Trim {
        name: String,
        /// Only what was written before this RFC 3339 time.
        #[arg(long)]
        before: Option<String>,
    },
}

#[derive(Subcommand)]
enum MineCmd {
    /// What you marked as yours (default), and your addresses.
    List,
    /// Mark one as yours (the vault must be unlocked): `git <remote
    /// address>` or `substack <publication address>`.
    Add { source: String, address: String },
    /// Take one off the list: by its id, or by source and address.
    #[command(alias = "rm")]
    Remove {
        #[arg(num_args = 1..=2, required = true)]
        target: Vec<String>,
    },
}

#[derive(Subcommand)]
enum MailCmd {
    /// Threads waiting on you (default), or --state all|new|fyi|replied|done…
    Threads {
        #[arg(long, default_value = "open")]
        state: String,
    },
    /// Mark a thread done.
    Done { id: String },
    /// Mark a thread as needing nothing from you.
    NotNeeded { id: String },
    /// Put a thread in any state (needs_reply, scheduling, opportunity, fyi, ignore, done…).
    Set { id: String, state: String },
    /// Your mail rules: list, add, remove.
    Rules {
        #[command(subcommand)]
        command: Option<MailRulesCmd>,
    },
    /// How new mail is sorted: status, --on/--off, --model, --now.
    Triage {
        #[arg(long, conflicts_with = "off")]
        on: bool,
        #[arg(long)]
        off: bool,
        /// sonnet (default), haiku, opus or a full model id
        #[arg(long)]
        model: Option<String>,
        /// sort what's waiting right away
        #[arg(long)]
        now: bool,
    },
    /// Draft a reply to a thread: written on the machine that watches Gmail
    /// and saved in your Gmail Drafts. Nothing is sent.
    Draft {
        id: String,
        /// what it should say, in your words (e.g. "yes, but next week")
        #[arg(long)]
        say: Option<String>,
        /// copy everyone on the message, not just the sender
        #[arg(long)]
        all: bool,
        /// don't wait for it to be written
        #[arg(long)]
        no_wait: bool,
    },
    /// Reply drafts: the latest, and where they're written; --model to change it.
    Drafts {
        /// sonnet (default), haiku, opus or a full model id
        #[arg(long)]
        model: Option<String>,
    },
    /// Embers that watch your mail, and how much of a message they see:
    /// --view headers|snippet|full (for every ember, or one with --ember).
    Embers {
        /// one ember (default: every ember without its own setting)
        #[arg(long)]
        ember: Option<String>,
        /// headers (sender, subject, date) · snippet (plus the start of the text) · full (the text)
        #[arg(long, value_parser = ["headers", "snippet", "full"])]
        view: Option<String>,
        /// a snippet's length (40–4000; default 300)
        #[arg(long)]
        chars: Option<i64>,
        /// the ember goes back to the setting for every ember
        #[arg(long, requires = "ember", conflicts_with_all = ["view", "chars"])]
        reset: bool,
    },
}

#[derive(Subcommand)]
enum CalendarCmd {
    /// Connected? Which account, your working hours.
    Status,
    /// Save your Google Cloud Desktop-app client, once Google accepts it:
    /// paste the JSON Google lets you download (or drop the file in), or
    /// just the secret. Read from the terminal or stdin, never argv.
    Setup {
        /// read the downloaded client JSON from this file
        #[arg(long)]
        file: Option<std::path::PathBuf>,
    },
    /// Sign in: open the address it prints, then paste the address your
    /// browser ended on.
    Connect,
    /// Forget the sign-in here.
    Disconnect,
    /// Forget the Google client and the sign-in here (then setup again).
    Reset,
    /// Your scheduling page (Google appointment schedule, Calendly,
    /// Cal.com…), offered in drafts that settle a time: `link <https://…>`,
    /// `link` to show it, `link --clear`.
    Link {
        /// https://… (not `url`: that's the global --url, the node to talk to)
        address: Option<String>,
        #[arg(long)]
        clear: bool,
    },
    /// The calendars the account can see.
    Calendars,
    /// When you're free in your working hours.
    Free {
        #[arg(long, default_value_t = 7)]
        days: i64,
        /// the shortest window worth listing
        #[arg(long, default_value_t = 30)]
        minutes: i64,
    },
    /// Your working hours: --days mon,tue,wed,thu,fri --hours 09:00-18:00
    /// --tz America/New_York --notice 12 --calendars <id,id> (empty = default).
    Hours {
        #[arg(long)]
        days: Option<String>,
        #[arg(long)]
        hours: Option<String>,
        #[arg(long = "tz")]
        time_zone: Option<String>,
        /// hours of notice before the first time it offers
        #[arg(long)]
        notice: Option<i64>,
        /// calendar ids that count as busy (default: primary + those shown)
        #[arg(long)]
        calendars: Option<String>,
    },
}

#[derive(Subcommand)]
enum MailRulesCmd {
    List,
    /// kind: from | domain | subject | list | plain ("plain" = an instruction
    /// in your words: for the sorter, or with --action draft for reply drafts).
    Add {
        kind: String,
        pattern: String,
        /// needs_reply | scheduling | opportunity | fyi | ignore | triage | draft (plain only)
        #[arg(long)]
        action: Option<String>,
        #[arg(long)]
        note: Option<String>,
    },
    Rm {
        id: String,
    },
}

#[derive(Subcommand)]
enum AgentsCmd {
    /// Every agent you have, wherever it lives: its host and whether it's
    /// live, whether it's stopped, its standing orders, its last report,
    /// what it's running and what waits for your OK, its unread messages.
    /// With the vault unlocked, also its charter and spend, clearance,
    /// boards and envelope.
    Roster,
    /// What an agent is doing now and what it did, newest first: each task in
    /// a line, how it ended, how long it took and how its report begins.
    /// Works without the vault, leaving out what is in it.
    Tasks(agent_work::Which),
    /// One of an agent's tasks, whole: what was asked and by whom, its
    /// report, its times and its cost (with the vault unlocked).
    Task {
        /// The task's id (at_…), as `agents tasks` lists it.
        id: String,
    },
    /// Stop an agent: every task of it that hasn't ended ends (a running
    /// one's process is stopped), its standing orders pause, and nothing of
    /// it runs — Ask can't hand it work, its key reads nothing, messages
    /// to it wait — until you start it again. Needs only you, not the vault.
    Stop {
        /// The agent's id or name.
        agent: String,
        /// Why, in your words (shown on its card).
        #[arg(long)]
        why: Option<String>,
    },
    /// Start a stopped agent again. Its standing orders stay paused until
    /// you resume them. Needs the vault unlocked.
    Start {
        /// The agent's id or name.
        agent: String,
    },
    /// The Claude accounts this machine's Claude Code agents run on: your
    /// usual sign-in, plus any extra account you pool. Caps keep agents to
    /// a share of each account's 5-hour and weekly limits.
    Accounts {
        #[command(subcommand)]
        command: Option<AccountsCmd>,
    },
    /// What each agent may read of your record: all (everything but the
    /// vault), compartments (only the areas, sources and Projects named)
    /// or none (no key; its tasks carry only your own words). A new agent
    /// starts with none until you raise it (`--memory all`, or
    /// `--compartments …`); agents you had before keep what they could
    /// read. With no agent, lists every agent's. Needs the vault unlocked.
    Clearance {
        /// The agent's id or name (omit to list every agent's).
        agent: Option<String>,
        /// all | compartments | none
        #[arg(long)]
        memory: Option<String>,
        /// Comma-separated: area:work, source:substack, project:<Project
        /// name> (implies --memory compartments).
        #[arg(long)]
        compartments: Option<String>,
        /// Comma-separated agent ids it may message ("" = none).
        #[arg(long)]
        talk: Option<String>,
        /// Comma-separated boards it may use ("" = none).
        #[arg(long)]
        boards: Option<String>,
    },
    /// What an agent can see beside its memories (notes, tasks, other
    /// agents, sources read in place, AI usage), and switch it: --on
    /// notes,agents --off usage. Changing it needs the vault unlocked.
    Sees {
        agent: String,
        #[command(flatten)]
        switches: sees::Switches,
    },
    /// The newest few things of each kind an agent would get now (needs the
    /// vault unlocked).
    Preview { agent: String },
    /// What your agents told you, newest first: when a run finished, didn't
    /// finish or needs you, and what an agent added itself. Works without
    /// the vault, leaving out what is in it. (Messages between agents:
    /// `hearthloom inbox`.)
    Messages(messages::Which),
    /// How an agent communicates: how much detail, which moments you're told
    /// of, and your note on style and what to always include. Its reports
    /// follow it; it never allows the agent anything. Needs the vault
    /// unlocked.
    Communicates {
        agent: String,
        #[command(flatten)]
        change: messages::Comms,
    },
    /// Tell an agent something to remember, in your own words: how you like
    /// things done, or what it should know. It follows it from its next job
    /// on, and the newer of two that disagree counts. It never changes what
    /// the agent may read or do. Needs the vault unlocked.
    Tell {
        agent: String,
        /// What it should remember, in quotes.
        words: String,
        /// The one these words take the place of (gd_…).
        #[arg(long)]
        instead_of: Option<String>,
    },
    /// What you told an agent, newest first, and what you took back. Needs
    /// the vault unlocked.
    Memory {
        agent: String,
        #[command(flatten)]
        change: agent_memory::Change,
    },
    /// What each agent is for: role, strengths, a monthly budget, the
    /// commands that count as reading (Claude Code), and whether Ask may
    /// use it. With no agent, lists every agent's. Needs the vault
    /// unlocked.
    Charter {
        /// The agent's id or name (omit to list every agent's).
        agent: Option<String>,
        /// One line: what it is for.
        #[arg(long)]
        role: Option<String>,
        /// Comma-separated: what it's good at ("" = none).
        #[arg(long)]
        strengths: Option<String>,
        /// Dollars a month (alerts at 80% and 100%), or `none`.
        #[arg(long)]
        budget: Option<String>,
        /// on | off — hold its new tasks once the budget is used.
        #[arg(long = "pause-at-budget")]
        pause_at_budget: Option<String>,
        /// Comma-separated commands whose Bash calls count as reading,
        /// e.g. "git log,git status" ("" = none).
        #[arg(long = "read-commands")]
        read_commands: Option<String>,
        /// on | off — may Ask hand this agent work?
        #[arg(long)]
        ask: Option<String>,
    },
    /// A Claude Code, Codex or Antigravity agent's environment on this node: network, the
    /// further paths it may write, the run secrets it gets, and the
    /// sandbox. With no agent, lists every one. Needs the vault unlocked.
    Envelope {
        /// The agent's id or name (omit to list every one).
        agent: Option<String>,
        /// none | allowlist | open
        #[arg(long)]
        network: Option<String>,
        /// Comma-separated hosts (implies --network allowlist).
        #[arg(long)]
        hosts: Option<String>,
        /// Comma-separated folders it may write besides its working folder.
        #[arg(long = "write-paths")]
        write_paths: Option<String>,
        /// Comma-separated run secrets its runs get ("" = none).
        #[arg(long)]
        secrets: Option<String>,
        /// on | off — Claude Code's own sandbox.
        #[arg(long)]
        sandbox: Option<String>,
        /// Put back the default (open network, sandbox off, nothing more).
        #[arg(long)]
        reset: bool,
    },
    /// The run secrets this node holds for agents (names only; a value is
    /// read from stdin, never the command line).
    Secret {
        #[command(subcommand)]
        command: Option<RunSecretCmd>,
    },
    /// One fetch task under the fetch envelope (network as set, no
    /// secrets, writes only in a scratch folder), then one acting task told
    /// its output as quoted data. The second asks for your OK.
    Chain {
        /// The Claude Code agent that fetches.
        #[arg(long = "fetch-agent")]
        fetch_agent: String,
        /// What to fetch.
        #[arg(long)]
        fetch: String,
        /// The agent that acts on it.
        #[arg(long)]
        agent: String,
        /// What to do with it.
        #[arg(long)]
        task: String,
        /// Comma-separated kinds of action the second task needs.
        #[arg(long)]
        needs: Option<String>,
    },
    /// Agent recipes: tasks and standing orders you fill in each time —
    /// fields, what they ask for, how to check the work (0.5.102). A draft
    /// shows everything a run would make and makes nothing.
    Recipes {
        #[command(subcommand)]
        command: RecipesCmd,
    },
    /// The latest tasks that carry checks, and answering the ones that are
    /// yours (`answer <task> <check> yes|no`).
    Checks {
        #[command(subcommand)]
        command: Option<ChecksCmd>,
    },
    /// Tool servers your Claude Code, Codex and Antigravity agents may use
    /// through Hearthloom, which decides every call (0.5.102). Changing them needs the vault open.
    Tools {
        #[command(subcommand)]
        command: Option<ToolsCmd>,
    },
    /// Hand an adopted ember skill to an agent's runs, or take it back
    /// (vault open).
    Skills {
        #[command(subcommand)]
        command: SkillsCmd,
    },
}

#[derive(Subcommand)]
enum ToolsCmd {
    /// The tool servers, and what each agent is granted (the default).
    List,
    /// Register a tool server: an MCP server Hearthloom starts over stdio.
    Add {
        /// 1–16 of a-z, 0-9 and -.
        name: String,
        /// Its program, by absolute path.
        #[arg(long)]
        command: String,
        /// An argument (repeat it).
        #[arg(long = "arg")]
        args: Vec<String>,
        /// The kinds of action its calls count as (comma-separated; none =
        /// other).
        #[arg(long, value_delimiter = ',')]
        classes: Vec<String>,
        /// It may reach the network.
        #[arg(long)]
        network: bool,
        /// It may write in the agent's working folder.
        #[arg(long)]
        writes_workdir: bool,
        /// It serves one task at a time.
        #[arg(long)]
        one_at_a_time: bool,
        /// Run it outside the sandbox (its calls then count as `other` too).
        #[arg(long)]
        no_sandbox: bool,
    },
    /// Remove a tool server.
    Remove { name: String },
    /// Grant a tool server to an agent: its tools are listed and kept as you
    /// see them; if they change, grant it again.
    Grant { agent: String, server: String },
    /// Take a tool server back from an agent.
    Revoke { agent: String, server: String },
}

#[derive(Subcommand)]
enum SkillsCmd {
    /// Hand an adopted skill (`<ember>:<item>`) to an agent's runs.
    Grant { agent: String, skill: String },
    /// Take it back.
    Revoke { agent: String, skill: String },
}

#[derive(Subcommand)]
enum RecipesCmd {
    /// Your recipes, each read whole or with why it can't be.
    List,
    /// Write a recipe from a file (a ---recipe block, then the objective).
    New {
        #[arg(long)]
        title: String,
        #[arg(long)]
        file: std::path::PathBuf,
        /// Keep it in the vault.
        #[arg(long)]
        private: bool,
    },
    /// What a run would make — the agent, what it's told, what each kind of
    /// action meets, its checks — made of nothing yet.
    Draft {
        /// The recipe's title or id.
        recipe: String,
        #[command(flatten)]
        ask: RecipeAsk,
    },
    /// Make it: one task, or with --order a standing order. Shows the draft
    /// and asks first (--yes for a script).
    Run {
        recipe: String,
        #[command(flatten)]
        ask: RecipeAsk,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(clap::Args)]
struct RecipeAsk {
    /// A field's value, key=value (repeat it).
    #[arg(long = "field")]
    fields: Vec<String>,
    /// The agent to give it to (its id or name); the recipe's pick otherwise.
    #[arg(long)]
    agent: Option<String>,
    /// Make a standing order rather than one task (needs the vault open).
    #[arg(long)]
    order: bool,
    /// The order's name (default: the recipe's title).
    #[arg(long)]
    name: Option<String>,
    /// The time zone for the order's schedule (default: this machine's).
    #[arg(long)]
    tz: Option<String>,
}

#[derive(Subcommand)]
enum ChecksCmd {
    /// The latest tasks that carry checks (the default).
    List,
    /// Answer one of a finished task's questions.
    Answer {
        task: String,
        /// The check's number, as `checks` lists it.
        index: usize,
        /// yes or no.
        answer: String,
        #[arg(long)]
        note: Option<String>,
    },
}

#[derive(Subcommand)]
enum RunSecretCmd {
    /// Every run secret's name and the agents that name it (the default).
    List,
    /// Seal one (its value from stdin).
    Set { name: String },
    /// Forget one.
    Forget { name: String },
}

#[derive(Subcommand)]
enum AccountsCmd {
    /// Each account: sign-in, usage, caps (the default).
    List,
    /// Add an extra account to pool, then sign it in with `login`.
    Add { label: String },
    /// Sign an account in with Claude Code's own sign-in (on this machine;
    /// `usual` is your usual sign-in).
    Login { account: String },
    /// Change an account: caps (percent), on/off, model families, name.
    Set {
        account: String,
        /// Use at most this % of the 5-hour limit.
        #[arg(long = "cap-5h")]
        cap_5h: Option<u8>,
        /// Use at most this % of the weekly limit.
        #[arg(long = "cap-week")]
        cap_week: Option<u8>,
        #[arg(long, conflicts_with = "off")]
        on: bool,
        #[arg(long)]
        off: bool,
        /// Only for agents on these model families: opus,sonnet,haiku,fable
        /// (empty string = any).
        #[arg(long)]
        models: Option<String>,
        #[arg(long)]
        rename: Option<String>,
    },
    /// Put an account at a place in the order (1 = tried first).
    Move {
        account: String,
        #[arg(long)]
        to: usize,
    },
    /// Remove an extra account (Claude Code signs it out here).
    Remove {
        account: String,
        #[arg(long)]
        yes: bool,
    },
    /// Re-read an account's sign-in; --usage also reads its usage now
    /// (a one-word run on that account).
    Check {
        account: String,
        #[arg(long)]
        usage: bool,
    },
    /// Move on to the next account when one is at its limit: on|off.
    Switching { value: String },
    /// When no account can run, use this node's Anthropic API key
    /// (billed): on|off.
    Fallback { value: String },
    /// Stop a run that goes past an account's cap: on|off.
    StopAtCap { value: String },
}

#[derive(Subcommand)]
enum EmberCmd {
    /// What installed embers bring besides a program — recipes and skills —
    /// and whether each is adopted (0.5.102).
    Contributions {
        /// One ember's only.
        ember: Option<String>,
        /// Only those whose title or text holds all these words.
        #[arg(long)]
        search: Option<String>,
    },
    /// Adopt one of an ember's recipes or skills at the text it holds now
    /// (it's printed first): only an adopted item reaches an agent, and a
    /// version with other text needs adopting again. Needs the vault open.
    Adopt {
        ember: String,
        /// Its path in the package, as `contributions` lists it.
        item: String,
        /// Only for these agents (ids or names, comma-separated); any agent
        /// otherwise.
        #[arg(long, value_delimiter = ',')]
        agents: Vec<String>,
    },
    /// Let an adopted recipe or skill go: it reaches no agent.
    Unadopt { ember: String, item: String },
    /// Your own publisher keys: an ember whose release signature the node
    /// checked under one counts as your own words; any other ember's text is
    /// its publisher's. Name a key by its public key (base64, as the
    /// registry lists it) or its fingerprint (ed25519:…); the node keeps
    /// fingerprints. Changing them needs the vault open.
    OwnKeys {
        #[arg(long)]
        add: Vec<String>,
        #[arg(long)]
        remove: Vec<String>,
    },
    /// Search the ember registry (--registry, or HEARTHLOOM_EMBER_REGISTRY).
    Search {
        query: Vec<String>,
        /// A registry: `public`, or a URL serving /.well-known/hearth-registry
        /// (default: HEARTHLOOM_EMBER_REGISTRY, else HEARTHLOOM_REGISTRY_URL).
        #[arg(long, env = "HEARTHLOOM_EMBER_REGISTRY")]
        registry: Option<String>,
        /// Only embers approved for hosted (cloud) nodes.
        #[arg(long)]
        cloud: bool,
    },
    /// An ember's registry page: versions, scopes, review status.
    Info {
        name: String,
        #[arg(long, env = "HEARTHLOOM_EMBER_REGISTRY")]
        registry: Option<String>,
    },
    /// Install or upgrade an ember: a registry name (fetched, verified —
    /// sha256 + Ed25519 — then scopes approved), or a folder / .zip you
    /// built (unreviewed; write ./name for a folder here).
    ///
    /// From a path, a script answers the prompt with --yes and names what
    /// the ember may do with --grant. An upgrade keeps what the installed
    /// version holds, so --yes alone covers it unless the new version asks
    /// for more. Exit codes: 0 done; 3 done but some scopes withheld (the
    /// output says how to re-run); 4 not installed, approval missing
    /// (--yes / --grant); 5 refused: a hosted node takes reviewed embers
    /// only; 1 anything else. With --json, one object whose `status` says
    /// the same.
    Install {
        /// A registry name, or a path to a package folder or .zip.
        name: String,
        /// A specific version (registry installs; default: latest).
        #[arg(long)]
        version: Option<String>,
        #[arg(long, env = "HEARTHLOOM_EMBER_REGISTRY")]
        registry: Option<String>,
        /// Skip the confirmation prompt (scripting).
        #[arg(long)]
        yes: bool,
        /// Scopes to grant, comma-separated (read,ingest,notify). Needed
        /// with --yes for a first install, and for an upgrade that asks for
        /// more than it holds.
        #[arg(long, value_delimiter = ',')]
        grant: Vec<String>,
        /// With --yes: also take an upgrade that starts a program where the
        /// installed version ran none, or publishes new files (exit 4
        /// `needs_review` without it).
        #[arg(long)]
        accept_changes: bool,
        /// If the ember needs a newer hearthloom, upgrade the host first.
        #[arg(long)]
        upgrade_host: bool,
    },
    /// Start an installed ember again.
    Enable { name: String },
    /// Stop an installed ember; its key, settings and data stay.
    Disable { name: String },
    /// An ember's settings (its manifest's config[]): none = list them,
    /// a key = show it, a key and a value = save it. Lists are
    /// comma-separated; booleans are true/false.
    Config {
        name: String,
        key: Option<String>,
        value: Option<String>,
        /// Clear the setting (back to its default).
        #[arg(long)]
        unset: bool,
    },
    /// Check installed embers against the registry; update outdated ones.
    Update {
        /// One ember (default: all installed).
        name: Option<String>,
        /// Report only; change nothing.
        #[arg(long)]
        check: bool,
        #[arg(long, env = "HEARTHLOOM_EMBER_REGISTRY")]
        registry: Option<String>,
        /// Answer for a script: an update keeps what it holds, and gets
        /// wider scopes only when --grant names them.
        #[arg(long)]
        yes: bool,
        /// Scopes an update may add, comma-separated.
        #[arg(long, value_delimiter = ',')]
        grant: Vec<String>,
        /// With --yes: also take an update that starts a program where the
        /// installed version ran none, or publishes new files.
        #[arg(long)]
        accept_changes: bool,
    },
    /// Install again the version an upgrade replaced (one back is kept):
    /// the same consent screen as any install from a folder.
    Rollback {
        name: String,
        #[arg(long)]
        yes: bool,
        #[arg(long, value_delimiter = ',')]
        grant: Vec<String>,
        #[arg(long)]
        accept_changes: bool,
    },
    /// Keep an ember at the version it has: `ember update` passes it by.
    Pin { name: String },
    /// Let `ember update` update it again.
    Unpin { name: String },
    /// Stop, revoke, and remove an ember (its data folder stays).
    Uninstall {
        name: String,
        #[arg(long)]
        yes: bool,
    },
    /// Lint a package dir with the daemon's real parser.
    Validate { path: PathBuf },
    /// Validate + zip a package for distribution.
    Pack {
        path: PathBuf,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Make a publisher signing key, once: its private part goes to --out
    /// (only you can read it; an existing file is never replaced), and the
    /// public key it prints is what you register with a registry.
    Keygen {
        /// Default: ~/.config/hearthloom/publisher.key.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Sign a package zip (from `ember pack`) for a registry: prints its
    /// release record — name, version, scopes, sha256 and the signature
    /// every node checks (with --json, the record a registry takes).
    Sign {
        package: PathBuf,
        /// Your key file (from `ember keygen`; default
        /// ~/.config/hearthloom/publisher.key).
        #[arg(long)]
        key: Option<PathBuf>,
        /// Your publisher handle (default: the manifest's `publisher`).
        #[arg(long)]
        publisher: Option<String>,
    },
    /// Check the registry's removals against the embers installed on the
    /// node, now (the node also does this once a day): a blocked version is
    /// switched off and what it brings stops being used; you're told either
    /// way. Its data is kept.
    Check,
    /// Installed embers on the node.
    List,
    /// Tail an ember's sidecar log.
    Logs {
        name: String,
        #[arg(short, long)]
        follow: bool,
    },
}

#[derive(Subcommand)]
enum SourceCmd {
    /// Register (or update) a virtual source mounted at a path.
    Register {
        /// Source name (e.g. "hearthfs").
        name: String,
        /// Mount path (a HearthFS mount, or any directory).
        #[arg(long)]
        mount: String,
        /// Adapter id; defaults to the source name.
        #[arg(long)]
        adapter: Option<String>,
        /// Trust tier for promoted episodes (imported|self|untrusted).
        #[arg(long, default_value = "imported")]
        trust: String,
        /// Treat the mount as a plain directory (no HearthFS magic paths).
        #[arg(long)]
        plain: bool,
    },
    /// Search a virtual source without materializing anything.
    Search {
        name: String,
        query: Vec<String>,
        #[arg(long, default_value = "20")]
        limit: usize,
    },
    /// Promote a file from a virtual source into an episode (or quarantine).
    Promote {
        name: String,
        /// Origin-relative path within the mount.
        path: String,
        /// Episode kind (default "file").
        #[arg(long)]
        kind: Option<String>,
        /// Explicit scope; omit to infer.
        #[arg(long)]
        scope: Option<String>,
        /// Token-fit budget (HearthFS mounts only).
        #[arg(long)]
        budget: Option<u32>,
    },
    /// Stop offering a mounted source on this node; --delete also removes
    /// a mail archive's file and index (e.g. once it lives on an
    /// always-on node of yours).
    Forget {
        name: String,
        #[arg(long)]
        delete: bool,
        #[arg(long)]
        yes: bool,
    },
    /// A mail archive's text search on this node: status, or on|off. Big
    /// archives (over 100,000 messages) wait for `on`; off gives the space
    /// back.
    Text {
        name: String,
        /// on | off
        value: Option<String>,
    },
}

#[derive(Subcommand)]
enum GmailCmd {
    /// Connect a Gmail or Google Workspace mailbox on this node (another
    /// address adds a mailbox; the same one reconnects it). The app password
    /// is read from stdin (prompted without echo at a terminal) and tested
    /// before it's kept.
    Connect {
        /// The address, e.g. you@gmail.com or you@your-company.example
        address: String,
    },
    /// Forget a mailbox's sign-in on this node (its archive stays).
    Disconnect {
        /// Which mailbox (needed when several are connected)
        address: Option<String>,
    },
    /// Every mailbox here: watch on/off, last check, last new mail, errors.
    Status,
    /// Turn a mailbox's live watch on or off, and/or set its catch-up interval.
    Watch {
        /// on | off
        state: Option<String>,
        /// Catch up every N minutes (1-60) even without a notice from Gmail.
        #[arg(long)]
        every: Option<u64>,
        /// Which mailbox (needed when several are connected)
        #[arg(long)]
        address: Option<String>,
    },
    /// A mailbox's options: the other addresses of yours that reach it,
    /// and whether embers with mail.watch may see it.
    Set {
        /// Which mailbox
        address: String,
        /// Your other addresses that arrive here (aliases), comma-separated;
        /// "" clears them. Mail from any of them counts as yours.
        #[arg(long)]
        aliases: Option<String>,
        /// on | off — whether embers that watch mail see this mailbox
        #[arg(long)]
        embers: Option<String>,
    },
}

#[derive(Subcommand)]
enum PeerCmd {
    /// Pairing status, cursors, and the last sync outcome.
    Status,
    /// Pair with your always-on node. Its `peer`-scope key (minted on THAT
    /// node: ☰ → API Keys) is read from stdin, never taken as an argument.
    Pair {
        /// The other node's address, e.g. https://brain.example.com
        address: String,
        /// What to call it on this node.
        #[arg(long, default_value = "cloud")]
        name: String,
    },
    /// Stop syncing with the paired node (and retire this node's key there).
    Unpair,
    /// Run one push+pull cycle right now.
    Sync {
        /// Re-offer EVERYTHING from the beginning (after re-pairing).
        #[arg(long)]
        full: bool,
    },
}

#[derive(Subcommand)]
enum QuarantineCmd {
    /// List pending proposals.
    List,
    /// Accept a proposal: saves it as a memory (nothing runs).
    Accept { id: String },
    /// Make its words a to-do on your Desk, to do or to give to an agent.
    Todo { id: String },
    /// Reject a proposal.
    Reject { id: String },
}

#[derive(Subcommand)]
enum IntentCmd {
    /// Watch for future episodes matching an FTS query.
    Add { name: String, query: Vec<String> },
    /// List intents with unseen-match counts.
    List,
    /// Remove an intent and its recorded matches.
    Rm { name: String },
    /// Show an intent's matches (marks them seen unless --peek).
    Matches {
        name: String,
        #[arg(long)]
        peek: bool,
    },
}

#[derive(Subcommand)]
enum DaemonCmd {
    /// Run the daemon in the foreground.
    Run,
    /// Check whether a daemon is up.
    Status,
}

#[derive(Subcommand)]
enum IngestCmd {
    /// Walk a git repository's history into episodes.
    Git {
        path: PathBuf,
        /// Explicit scope; omit to infer (known project > identity > personal).
        #[arg(long)]
        scope: Option<String>,
    },
    /// Ingest an ICS calendar file.
    Ics {
        file: PathBuf,
        /// Explicit scope; omit to infer (known event > identity > personal).
        #[arg(long)]
        scope: Option<String>,
    },
    /// Ingest an mbox mail archive (e.g. Gmail Takeout). The scan runs
    /// daemon-side in the background (progress in daemon.log).
    Mbox {
        file: PathBuf,
        #[arg(long)]
        scope: Option<String>,
        /// Keep only messages carrying any of these X-Gmail-Labels
        /// (comma-separated, e.g. "Sent,Category Personal,Starred").
        #[arg(long, value_delimiter = ',')]
        include_labels: Vec<String>,
        /// Drop messages carrying any of these labels (Spam/Trash are
        /// always dropped either way).
        #[arg(long, value_delimiter = ',')]
        exclude_labels: Vec<String>,
    },
    /// Ingest a Claude.ai or ChatGPT conversations.json export.
    Chatlog {
        file: PathBuf,
        #[arg(long)]
        scope: Option<String>,
    },
    /// Ingest local Claude Code session transcripts.
    ClaudeCode {
        /// Projects directory (default ~/.claude/projects).
        dir: Option<PathBuf>,
        #[arg(long)]
        scope: Option<String>,
    },
    /// Ingest macOS iMessage history (chat.db; needs Full Disk Access).
    Imessage {
        /// Path to chat.db (default ~/Library/Messages/chat.db).
        db: Option<PathBuf>,
        #[arg(long)]
        scope: Option<String>,
    },
    /// Ingest Apple Photos metadata: timestamps, GPS, and place names —
    /// a location trace without decoding images (needs Full Disk Access).
    Photos {
        /// Photos library path (default ~/Pictures/Photos Library.photoslibrary).
        library: Option<PathBuf>,
        #[arg(long)]
        scope: Option<String>,
    },
    /// Ingest a Substack publication's public archive (subdomain or
    /// custom domain).
    Substack {
        /// Publication URL, e.g. meditations.example.com
        url: String,
        #[arg(long)]
        scope: Option<String>,
    },
    /// Ingest Chrome browsing history (all profiles; no permissions needed).
    Chrome {
        /// Chrome data dir or a single profile dir (default: all profiles).
        dir: Option<PathBuf>,
        #[arg(long)]
        scope: Option<String>,
    },
    /// Ingest an extracted ChatGPT data export (the multi-chunk
    /// conversations-*.json directory). Runs daemon-side in the background —
    /// it's thousands of conversations plus image assets.
    Openai {
        /// The extracted export directory.
        dir: PathBuf,
        #[arg(long)]
        scope: Option<String>,
    },
}

#[derive(Subcommand)]
enum IdentityCmd {
    /// Claim an identity for an entity: "email jon@harbor.example is also me."
    /// If another entity owns it, that entity is merged in (reversibly).
    Claim {
        /// Attribute kind: email | phone | handle | repo-url …
        kind: String,
        value: String,
        /// The entity this identity belongs to.
        #[arg(long = "as")]
        entity: String,
        /// Context this identity carries; material ingested through it
        /// defaults to this scope (e.g. a company email is `work`).
        #[arg(long)]
        scope: Option<String>,
    },
    /// List pending "is this the same entity?" questions.
    Reviews,
    /// Answer a review question.
    Resolve {
        review_id: String,
        #[arg(long, conflicts_with = "distinct")]
        same: bool,
        #[arg(long)]
        distinct: bool,
    },
    /// Merge one entity into another directly (reversible).
    Merge {
        loser: String,
        #[arg(long)]
        into: String,
    },
    /// List recent merges.
    Merges,
    /// Undo a merge by id.
    Revert { merge_id: String },
}

// The daemon must keep serving WHILE consolidation grinds: on a
// 1-vCPU cloud machine the default runtime gets ONE worker and a
// boot-time backfill starves the accept loop into 502s (2026-07-18).
#[tokio::main(worker_threads = 4)]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    // The daemon narrates (inbox, consolidation) at info; one-shot CLI
    // commands stay quiet.
    let default_filter = if matches!(cli.command, Cmd::Daemon { .. }) {
        "info"
    } else {
        "warn"
    };
    // Sentry bridge attached unconditionally — inert unless the daemon
    // path (`hearthloom daemon run`, what launchd runs) later finds a
    // SENTRY_DSN and binds a client (hearthloom_daemon::apm).
    {
        use tracing_subscriber::layer::SubscriberExt;
        use tracing_subscriber::util::SubscriberInitExt;
        tracing_subscriber::registry()
            .with(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| default_filter.into()),
            )
            .with(tracing_subscriber::fmt::layer())
            .with(hearthloom_daemon::apm::tracing_layer())
            .init();
    }
    let home = Home::resolve()?;
    let url = cli.url.clone();
    let as_json = cli.json;

    match cli.command {
        Cmd::Init => {
            home.init()?;
            let suites = eval::scaffold(home.root())?;
            println!("initialized {}", home.root().display());
            for path in &suites {
                println!(
                    "  eval:   {} (example — replace with your own ground truth)",
                    path.display()
                );
            }
            println!("  db:     {}", home.db_path().display());
            println!("  raw:    {}", home.raw_dir().display());
            println!(
                "  config: {}",
                home.config_dir().join("development.yaml").display()
            );
            println!(
                "  settings: optional ones (registry, provisioner, HearthFS…) go in {} — see README → Configuration",
                home.root().join(".env").display()
            );
        }
        Cmd::Daemon { command } => match command {
            DaemonCmd::Run => hearthloom_daemon::run(home).await?,
            DaemonCmd::Status => {
                let client = Client::with_url(home, url.clone())?;
                if client.daemon_running().await {
                    println!("daemon running at {}", client.base_url());
                } else {
                    println!("daemon not running (expected at {})", client.base_url());
                }
            }
        },
        Cmd::Ingest { source } => {
            // Ingest reads this machine's files and hands them (or their
            // paths) to this machine's node; peer sync carries them on.
            local_only("ingest", &url)?;
            // TCC-gated sources: if this process can't read them, the
            // daemon (which can hold its own Full Disk Access grant) tries.
            if let Some((adapter, path, scope)) = match &source {
                IngestCmd::Imessage { db, scope } => Some(("imessage", db.clone(), scope.clone())),
                IngestCmd::Photos { library, scope } => {
                    Some(("photos", library.clone(), scope.clone()))
                }
                _ => None,
            } {
                let client = Client::new(home)?;
                return ingest_tcc_source(&client, adapter, path, scope).await;
            }
            // Every mbox run goes daemon-side, filtered or not: a Takeout
            // archive can be tens of GB, so the daemon streams it in batches
            // (never the whole archive in memory), detached, and reports
            // through daemon.log instead of holding this process open.
            if let IngestCmd::Mbox {
                file,
                scope,
                include_labels,
                exclude_labels,
            } = &source
            {
                // the daemon runs elsewhere: it needs the whole path
                let file = std::fs::canonicalize(file)
                    .map_err(|e| anyhow::anyhow!("{}: {e}", file.display()))?;
                let client = Client::new(home)?;
                let result = client
                    .post(
                        "/v1/ingest/local",
                        &mbox_ingest_body(&file, scope, include_labels, exclude_labels),
                    )
                    .await?;
                println!(
                    "{}",
                    result["note"].as_str().unwrap_or("started daemon-side")
                );
                return Ok(());
            }
            // ChatGPT exports run daemon-side: thousands of conversations plus
            // image assets the daemon copies into its raw/ tree.
            if let IngestCmd::Openai { dir, scope } = &source {
                let client = Client::new(home)?;
                let result = client
                    .post(
                        "/v1/ingest/local",
                        &json!({
                            "actor": "human:cli",
                            "adapter": "openai",
                            "path": dir.display().to_string(),
                            "scope": scope,
                        }),
                    )
                    .await?;
                println!(
                    "{}",
                    result["note"].as_str().unwrap_or("started daemon-side")
                );
                return Ok(());
            }
            // conversations the export flags "do not remember", draft or not
            let mut flagged: Vec<(String, String)> = Vec::new();
            let (drafts, actor, label) = match source {
                IngestCmd::Git { path, scope } => (
                    hearthloom_adapters::git::ingest(&path, scope.as_deref())?,
                    "adapter:git",
                    path.display().to_string(),
                ),
                IngestCmd::Ics { file, scope } => (
                    hearthloom_adapters::ics::ingest(&file, scope.as_deref())?,
                    "adapter:ics",
                    file.display().to_string(),
                ),
                // Intercepted and routed daemon-side above.
                IngestCmd::Mbox { .. } => unreachable!("mbox runs daemon-side"),
                IngestCmd::Chatlog { file, scope } => {
                    let read = hearthloom_adapters::chatlog::read(&file, scope.as_deref())?;
                    flagged = read.flagged;
                    (read.drafts, "adapter:chatlog", file.display().to_string())
                }
                IngestCmd::ClaudeCode { dir, scope } => {
                    let dir = dir.unwrap_or_else(|| {
                        PathBuf::from(std::env::var("HOME").unwrap_or_default())
                            .join(".claude/projects")
                    });
                    (
                        hearthloom_adapters::claude_code::ingest(&dir, scope.as_deref())?,
                        "adapter:claude-code",
                        dir.display().to_string(),
                    )
                }
                IngestCmd::Imessage { db, scope } => {
                    let db = db.unwrap_or_else(|| {
                        PathBuf::from(std::env::var("HOME").unwrap_or_default())
                            .join("Library/Messages/chat.db")
                    });
                    (
                        hearthloom_adapters::imessage::ingest(&db, scope.as_deref())?,
                        "adapter:imessage",
                        db.display().to_string(),
                    )
                }
                IngestCmd::Photos { library, scope } => {
                    let library = match library {
                        Some(library) => library,
                        None => hearthloom_adapters::photos::default_library()?,
                    };
                    (
                        hearthloom_adapters::photos::ingest(&library, scope.as_deref())?,
                        "adapter:photos",
                        library.display().to_string(),
                    )
                }
                IngestCmd::Substack { url, scope } => (
                    hearthloom_adapters::substack::ingest(&url, scope.as_deref())?,
                    "adapter:substack",
                    url,
                ),
                IngestCmd::Chrome { dir, scope } => {
                    let dir = match dir {
                        Some(dir) => dir,
                        None => hearthloom_adapters::chrome::default_data_dir()?,
                    };
                    (
                        hearthloom_adapters::chrome::ingest(&dir, scope.as_deref())?,
                        "adapter:chrome",
                        dir.display().to_string(),
                    )
                }
                // Intercepted and routed daemon-side above.
                IngestCmd::Openai { .. } => unreachable!("openai runs daemon-side"),
            };
            println!("parsed {} episodes from {label}", drafts.len());
            let client = Client::new(home)?;
            let mut totals = (0usize, 0usize, 0usize, 0usize);
            // Chunk by payload size, not draft count: bodies vary from a
            // one-line commit to a 64KB transcript.
            const CHUNK_BYTES: usize = 8 * 1024 * 1024;
            let mut chunks: Vec<Vec<&hearthloom_core::EpisodeDraft>> = vec![vec![]];
            let mut current_bytes = 0usize;
            for draft in &drafts {
                let size = draft.body.len() + 512;
                if current_bytes + size > CHUNK_BYTES && !chunks.last().unwrap().is_empty() {
                    chunks.push(vec![]);
                    current_bytes = 0;
                }
                chunks.last_mut().unwrap().push(draft);
                current_bytes += size;
            }
            for chunk in chunks {
                let batch = json!({
                    "actor": actor,
                    "episodes": chunk,
                });
                let report = client.post("/v1/ingest", &batch).await?;
                totals.0 += report["episodes_new"].as_u64().unwrap_or(0) as usize;
                totals.1 += report["episodes_existing"].as_u64().unwrap_or(0) as usize;
                totals.2 += report["entities_created"].as_u64().unwrap_or(0) as usize;
                totals.3 += report["edges_created"].as_u64().unwrap_or(0) as usize;
            }
            println!(
                "ingested: {} new episodes ({} already present), {} new entities, {} new edges",
                totals.0, totals.1, totals.2, totals.3
            );
            // A flagged conversation the daemon got a private draft of is
            // vaulted by /v1/ingest; one with no turns left has no draft,
            // yet a copy an earlier reader stored of it goes into the vault.
            let episodes: Vec<String> = flagged
                .iter()
                .flat_map(|(source, id)| hearthloom_core::store::same_record(source, id))
                .map(|(source, id)| hearthloom_core::ids::episode_id(&source, &id))
                .collect();
            if !episodes.is_empty() {
                let report = client
                    .post(
                        "/v1/scope",
                        &json!({"actor": actor, "episodes": episodes, "scope": "private"}),
                    )
                    .await?;
                let moved = report["episodes_relabeled"].as_u64().unwrap_or(0);
                if moved > 0 {
                    println!("{moved} stored before now private");
                }
            }
        }
        Cmd::Search { query, limit } => {
            let query = query.join(" ");
            let client = Client::with_url(home, url.clone())?;
            let result = client
                .get(
                    "/v1/search",
                    &[("q", query.clone()), ("limit", limit.to_string())],
                )
                .await?;
            let hits = result["hits"].as_array().cloned().unwrap_or_default();
            if hits.is_empty() {
                println!("no results for {query:?}");
            }
            for hit in hits {
                println!(
                    "{}  [{}/{}]  {}",
                    hit["event_time"]
                        .as_str()
                        .map(|t| &t[..10])
                        .unwrap_or("????-??-??"),
                    hit["source"].as_str().unwrap_or("?"),
                    hit["kind"].as_str().unwrap_or("?"),
                    hit["title"].as_str().unwrap_or(""),
                );
                if let Some(snippet) = hit["snippet"].as_str() {
                    println!("    {}", snippet.replace('\n', " "));
                }
                println!("    id: {}", hit["episode_id"].as_str().unwrap_or(""));
            }
        }
        Cmd::Recall {
            on,
            from,
            to,
            entity,
        } => {
            let client = Client::with_url(home, url.clone())?;
            let mut query: Vec<(&str, String)> = Vec::new();
            if let Some(on) = on {
                query.push(("on", on));
            }
            if let (Some(from), Some(to)) = (from, to) {
                query.push(("from", from));
                query.push(("to", to));
            }
            if let Some(entity) = entity {
                query.push(("entity", entity));
            }
            if query.is_empty() {
                anyhow::bail!("recall needs --on DATE, --from/--to, or --entity NAME");
            }
            // The terminal printer is already compact; ask for full rows.
            query.push(("detail", "full".into()));
            let result = client.get("/v1/recall", &query).await?;
            print_recall(&result);
        }
        Cmd::Entity { name } => {
            let name = name.join(" ");
            let client = Client::with_url(home, url.clone())?;
            let dossier = client
                .get(&format!("/v1/entity/{}", urlencode(&name)), &[])
                .await?;
            print_dossier(&dossier);
        }
        Cmd::Identity { command } => {
            let client = Client::with_url(home, url.clone())?;
            handle_identity(&client, command).await?;
        }
        Cmd::Scope {
            target,
            scope,
            cascade,
            by_source,
        } => {
            let client = Client::with_url(home, url.clone())?;
            let mut body = json!({
                "actor": "human:cli",
                "scope": scope,
                "cascade": cascade,
            });
            body[if by_source { "source" } else { "entity" }] = json!(target);
            let result = client.post("/v1/scope", &body).await?;
            println!(
                "{} is now scope {} ({} episodes relabeled)",
                result["target"].as_str().unwrap_or("?"),
                result["scope"].as_str().unwrap_or("?"),
                result["episodes_relabeled"]
            );
        }
        Cmd::Index => {
            let client = Client::with_url(home, url.clone())?;
            let result = client.post("/v1/index", &json!({})).await?;
            println!(
                "wrote {} ({} lines, {} bytes)",
                result["path"].as_str().unwrap_or("?"),
                result["lines"],
                result["bytes"]
            );
        }
        Cmd::Gmail { cmd } => {
            let client = Client::with_url(home, url.clone())?;
            let on_off = |v: Option<&str>, what: &str| -> Result<Option<bool>> {
                match v {
                    None => Ok(None),
                    Some("on") => Ok(Some(true)),
                    Some("off") => Ok(Some(false)),
                    Some(other) => anyhow::bail!("{what} takes on or off, not {other:?}"),
                }
            };
            let (watch, every, address) = match cmd {
                Some(GmailCmd::Connect { address }) => {
                    return ops::gmail_connect(&client, &address).await;
                }
                Some(GmailCmd::Disconnect { address }) => {
                    let out = client
                        .post(
                            "/v1/integrations/gmail",
                            &serde_json::json!({"actor": "human:cli", "disconnect": true,
                                                "address": address}),
                        )
                        .await?;
                    println!(
                        "{} disconnected on this node — the mail already pulled stays",
                        out["disconnected"].as_str().unwrap_or("Gmail")
                    );
                    return Ok(());
                }
                Some(GmailCmd::Set {
                    address,
                    aliases,
                    embers,
                }) => {
                    let aliases: Option<Vec<String>> = aliases.map(|a| {
                        a.split(',')
                            .map(|x| x.trim().to_string())
                            .filter(|x| !x.is_empty())
                            .collect()
                    });
                    let embers = on_off(embers.as_deref(), "--embers")?;
                    if aliases.is_none() && embers.is_none() {
                        anyhow::bail!("say what to set: --aliases and/or --embers");
                    }
                    return ops::gmail_set(&client, &address, aliases, embers, as_json).await;
                }
                None | Some(GmailCmd::Status) => (None, None, None),
                Some(GmailCmd::Watch {
                    state,
                    every,
                    address,
                }) => (on_off(state.as_deref(), "watch")?, every, address),
            };
            ops::gmail(&client, address.as_deref(), watch, every, as_json).await?;
        }
        Cmd::ShowMemory { id } => {
            let client = Client::with_url(home, url.clone())?;
            ops::show(&client, &id, as_json).await?;
        }
        Cmd::Provenance { id } => {
            let client = Client::with_url(home, url.clone())?;
            ops::provenance(&client, &id, as_json).await?;
        }
        Cmd::Peer { cmd } => {
            let client = Client::with_url(home, url.clone())?;
            let result = match cmd {
                PeerCmd::Status => client.get("/v1/peer", &[]).await?,
                PeerCmd::Pair { address, name } => {
                    return ops::peer_pair(&client, &address, &name, as_json).await;
                }
                PeerCmd::Unpair => return ops::peer_unpair(&client, as_json).await,
                PeerCmd::Sync { full } => {
                    client
                        .post(
                            "/v1/peer/sync-now",
                            &serde_json::json!({"actor": "human:cli", "full": full}),
                        )
                        .await?
                }
            };
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
        Cmd::Events { since, limit } => {
            let client = Client::with_url(home, url.clone())?;
            let result = client
                .get(
                    "/v1/events",
                    &[("since", since.to_string()), ("limit", limit.to_string())],
                )
                .await?;
            for event in result["events"].as_array().cloned().unwrap_or_default() {
                println!(
                    "{}  {}  {}  {}",
                    event["seq"],
                    event["ts"].as_str().unwrap_or(""),
                    event["actor"].as_str().unwrap_or(""),
                    event["kind"].as_str().unwrap_or(""),
                );
            }
            println!("next cursor: {}", result["next_cursor"]);
        }
        Cmd::Eval {
            file,
            ask,
            suite,
            only,
        } => {
            let name =
                suite.unwrap_or_else(|| if ask { "ask-eval" } else { "personal-eval" }.to_string());
            let path = eval::resolve(home.root(), &name, file)?;
            let client = Client::with_url(home, url.clone())?;
            if ask {
                eval::run_ask(&client, &path, &only).await?;
            } else {
                eval::run(&client, &path).await?;
            }
        }
        Cmd::Bench { iterations } => {
            let client = Client::with_url(home, url.clone())?;
            bench::run(&client, iterations).await?;
        }
        Cmd::Query { question, verbose } => {
            let question = question.join(" ");
            if question.trim().is_empty() {
                anyhow::bail!("usage: hearthloom query <question>");
            }
            let client = Client::with_url(home, url.clone())?;
            eprintln!("(thinking across the brain — this spends tokens…)");
            let result = client
                .post(
                    "/v1/query",
                    &json!({"actor": "human:cli", "question": question}),
                )
                .await?;
            if verbose {
                for step in result["transcript"].as_array().cloned().unwrap_or_default() {
                    eprintln!(
                        "  round {}: {} {} — {}",
                        step["round"],
                        step["tool"].as_str().unwrap_or("?"),
                        step["args"],
                        step["why"].as_str().unwrap_or("")
                    );
                }
            }
            println!("{}", result["answer"].as_str().unwrap_or(""));
            let citations = result["citations"].as_array().cloned().unwrap_or_default();
            if !citations.is_empty() {
                println!(
                    "\ncitations: {}",
                    citations
                        .iter()
                        .filter_map(|c| c.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            eprintln!("({} tool rounds)", result["rounds"]);
            if result["incomplete"] == json!(true) {
                eprintln!(
                    "(it stopped before it was done — \"keep looking\" in the dashboard's Ask panel carries on from here)"
                );
            }
        }
        Cmd::Quarantine { command } => {
            let client = Client::with_url(home, url.clone())?;
            match command {
                QuarantineCmd::List => {
                    let result = client.get("/v1/quarantine", &[]).await?;
                    let pending = result["pending"].as_array().cloned().unwrap_or_default();
                    if as_json {
                        println!("{result}");
                        return Ok(());
                    }
                    if pending.is_empty() {
                        println!("no pending proposals.");
                    }
                    for entry in pending {
                        println!(
                            "{}  {}  [{}]  {}",
                            entry["id"].as_str().unwrap_or("?"),
                            entry["proposed_at"].as_str().unwrap_or(""),
                            entry["actor"].as_str().unwrap_or("?"),
                            // all of it: accepting saves what is here
                            entry["content"],
                        );
                    }
                }
                ref resolved @ (QuarantineCmd::Accept { ref id }
                | QuarantineCmd::Todo { ref id }
                | QuarantineCmd::Reject { ref id }) => {
                    let (resolution, done) = match resolved {
                        QuarantineCmd::Accept { .. } => ("accept", "saved; nothing will run"),
                        QuarantineCmd::Todo { .. } => ("todo", "added to your to-dos"),
                        _ => ("reject", "rejected"),
                    };
                    let result = client
                        .post(
                            &format!("/v1/quarantine/{id}"),
                            &json!({
                                "actor": "human:cli",
                                "resolution": resolution,
                            }),
                        )
                        .await?;
                    if as_json {
                        println!("{result}");
                        return Ok(());
                    }
                    match result["episode_id"]
                        .as_str()
                        .or_else(|| result["task_id"].as_str())
                    {
                        Some(id) => println!("{done} ({id})"),
                        None => println!("{done}"),
                    }
                }
            }
        }
        Cmd::Source {
            command: SourceCmd::Forget { name, delete, yes },
        } => {
            let client = Client::with_url(home, url.clone())?;
            if delete && !yes {
                use std::io::{IsTerminal, Write};
                if !std::io::stdin().is_terminal() {
                    anyhow::bail!("deleting needs --yes when no one is at a terminal to confirm");
                }
                eprint!("delete {name}'s archive file and index on this node? [y/N] ");
                std::io::stderr().flush().ok();
                let mut line = String::new();
                std::io::stdin().read_line(&mut line)?;
                if !matches!(line.trim(), "y" | "Y" | "yes") {
                    anyhow::bail!("nothing deleted");
                }
            }
            let res = client
                .delete(
                    &format!("/v1/sources/virtual/{}", urlencode(&name)),
                    &[("delete", delete.to_string())],
                )
                .await?;
            if as_json {
                println!("{res}");
            } else {
                println!("✓ {name} is no longer offered here");
                for path in res["deleted"].as_array().into_iter().flatten() {
                    println!("  deleted {}", path.as_str().unwrap_or("?"));
                }
            }
        }
        Cmd::Source {
            command: SourceCmd::Text { name, value },
        } => {
            let client = Client::with_url(home, url.clone())?;
            source_text(&client, &name, value, as_json).await?;
        }
        Cmd::Source { command } => {
            let client = Client::with_url(home, url.clone())?;
            client.ensure_daemon().await?;
            handle_source(&client, command).await?;
        }
        Cmd::Intent { command } => {
            let client = Client::with_url(home, url.clone())?;
            handle_intent(&client, command).await?;
        }
        Cmd::Consolidate => {
            let client = Client::with_url(home, url.clone())?;
            let summary = client.post("/v1/consolidate", &json!({})).await?;
            println!(
                "embedded {} chunks (coverage {}/{})",
                summary["chunks_embedded"],
                summary["embedding_coverage"]["embedded"],
                summary["embedding_coverage"]["total"],
            );
            for fired in summary["intents_fired"]
                .as_array()
                .cloned()
                .unwrap_or_default()
            {
                println!(
                    "intent {} fired: {} new matches",
                    fired["intent"].as_str().unwrap_or("?"),
                    fired["new_matches"]
                );
            }
            match (
                summary["llm_configured"].as_bool().unwrap_or(false),
                summary["semantic_summary_written"]
                    .as_bool()
                    .unwrap_or(false),
            ) {
                (false, _) => println!("semantic digest: no LLM provider configured"),
                (true, true) => println!("semantic digest: written"),
                (true, false) => println!("semantic digest: up to date"),
            }
            println!(
                "BRAIN.md {}",
                if summary["brain_index_updated"].as_bool().unwrap_or(false) {
                    "updated"
                } else {
                    "unchanged"
                }
            );
        }
        Cmd::Auth { command } => match command {
            AuthCmd::Login { email, key } => {
                let base = match url.clone() {
                    Some(url) => url,
                    // this machine's daemon, wherever its config puts it
                    None => Client::with_url(home.clone(), None)?.base_url().to_string(),
                };
                let base = base.trim_end_matches('/');
                if key {
                    ops::auth_keep_key(base).await?;
                } else {
                    ops::auth_login(base, email).await?;
                }
            }
            AuthCmd::Status => {
                let client = Client::with_url(home, url.clone())?;
                ops::auth_status(&client).await?;
            }
            AuthCmd::SetupCode => {
                local_only("the setup code", &url)?;
                match std::fs::read_to_string(home.root().join("setup-code")) {
                    Ok(code) if !code.trim().is_empty() => println!("{}", code.trim()),
                    _ => anyhow::bail!(
                        "no setup code here: this node already has a login, or its daemon hasn't started yet"
                    ),
                }
            }
            AuthCmd::Logout => {
                let client = Client::with_url(home, url.clone())?;
                ops::auth_logout(&client).await?;
            }
        },
        Cmd::Status => {
            let client = Client::with_url(home, url.clone())?;
            ops::status(&client, as_json).await?;
        }
        Cmd::Doctor => {
            let client = Client::with_url(home, url.clone())?;
            ops::doctor(&client).await?;
        }
        Cmd::Task { command } => match command {
            TaskCmd::Add { description, note } => {
                let note = note.read()?;
                let client = Client::with_url(home, url.clone())?;
                ops::task_add(&client, &description.join(" "), note, as_json).await?;
            }
            TaskCmd::Edit {
                id,
                line,
                note,
                no_note,
            } => {
                let note = match no_note {
                    true => Some(None),
                    false => note.read()?.map(Some),
                };
                let client = Client::with_url(home, url.clone())?;
                ops::task_edit(&client, &id, line, note, as_json).await?;
            }
            TaskCmd::Propose {
                line,
                agent,
                note,
                done_when,
                from,
            } => {
                let note = note.read()?.unwrap_or_default();
                let client = Client::with_url(home, url.clone())?;
                let work = json!({
                    "line": line.join(" "), "note": note, "agent": agent,
                    "done_when": done_when, "from": from,
                });
                ops::task_propose(&client, &work, as_json).await?;
            }
            TaskCmd::List {
                mine,
                with_agents,
                agents_own,
            } => {
                let client = Client::with_url(home, url.clone())?;
                let only = [
                    (mine, "mine"),
                    (with_agents, "with_agents"),
                    (agents_own, "agents_own"),
                ];
                let only = only.iter().find(|(on, _)| *on).map(|(_, part)| *part);
                ops::task_list(&client, only, as_json).await?;
            }
            TaskCmd::Show { id } => {
                let client = Client::with_url(home, url.clone())?;
                ops::task_show(&client, &id, as_json).await?;
            }
            TaskCmd::Done { id } => {
                let client = Client::with_url(home, url.clone())?;
                ops::task_move(&client, &id, "complete", "done", as_json).await?;
            }
            TaskCmd::Reopen { id } => {
                let client = Client::with_url(home, url.clone())?;
                ops::task_move(&client, &id, "uncomplete", "back on your list", as_json).await?;
            }
            TaskCmd::TakeBack { id } => {
                let client = Client::with_url(home, url.clone())?;
                ops::task_move(&client, &id, "take-back", "yours again", as_json).await?;
            }
            TaskCmd::Dismiss { id } => {
                let client = Client::with_url(home, url.clone())?;
                ops::task_move(&client, &id, "dismiss", "dismissed", as_json).await?;
            }
            TaskCmd::Give {
                id,
                to,
                ask,
                say,
                no_note,
                done_when,
                decides,
            } => {
                let client = Client::with_url(home, url.clone())?;
                let to = if ask { Some("ask".to_string()) } else { to };
                let done = (done_when.as_str(), decides.as_str());
                ops::task_give(&client, &id, to, say, !no_note, done, as_json).await?;
            }
        },
        Cmd::Note { command } => {
            let client = Client::with_url(home, url.clone())?;
            match command {
                NoteCmd::New { title } => ops::note_new(&client, title).await?,
                NoteCmd::List => ops::note_list(&client).await?,
            }
        }
        Cmd::Key { command } => {
            let client = Client::with_url(home, url.clone())?;
            match command {
                KeyCmd::Mint { name, scopes } => ops::key_mint(&client, &name, &scopes).await?,
                KeyCmd::List => ops::key_list(&client, as_json).await?,
                KeyCmd::Revoke { id } => ops::key_revoke(&client, &id).await?,
            }
        }
        Cmd::Vault { action, minutes } => {
            let client = Client::with_url(home, url.clone())?;
            ops::vault(&client, action.as_deref(), minutes).await?;
        }
        Cmd::Secret { command } => match command {
            SecretCmd::Set { key } => ops::secret_set(&home, &key)?,
            SecretCmd::List => ops::secret_list(&home)?,
        },
        Cmd::Export { out, with_archives } => {
            let client = Client::with_url(home, url.clone())?;
            ops::export(&client, out, with_archives).await?;
        }
        Cmd::Node {
            name,
            thinking,
            imports,
            archives,
        } => {
            let client = Client::with_url(home, url.clone())?;
            ops::node(&client, name, thinking, imports, archives, as_json).await?;
        }
        Cmd::Sync { now, full } => {
            let client = Client::with_url(home, url.clone())?;
            ops::sync(&client, now, full).await?;
        }
        Cmd::Upgrade { check } => {
            let client = Client::with_url(home, url.clone())?;
            ops::upgrade(&client, check).await?;
        }
        Cmd::Calendar { command } => {
            use calendar::Op;
            let op = match command.unwrap_or(CalendarCmd::Status) {
                CalendarCmd::Status => Op::Status,
                CalendarCmd::Setup { file } => Op::Setup { file },
                CalendarCmd::Connect => Op::Connect,
                CalendarCmd::Disconnect => Op::Disconnect,
                CalendarCmd::Reset => Op::Reset,
                CalendarCmd::Link { address, clear } => Op::Link {
                    url: address,
                    clear,
                },
                CalendarCmd::Calendars => Op::Calendars,
                CalendarCmd::Free { days, minutes } => Op::Free { days, minutes },
                CalendarCmd::Hours {
                    days,
                    hours,
                    time_zone,
                    notice,
                    calendars,
                } => Op::Hours {
                    days,
                    hours,
                    time_zone,
                    notice,
                    calendars,
                },
            };
            let client = Client::with_url(home, url.clone())?;
            calendar::run(&client, op, as_json).await?;
        }
        Cmd::Mail { command } => {
            use mail::Op;
            let op = match command.unwrap_or(MailCmd::Threads {
                state: "open".into(),
            }) {
                MailCmd::Threads { state } => Op::Threads(state),
                MailCmd::Done { id } => Op::Set(id, "done".into()),
                MailCmd::NotNeeded { id } => Op::Set(id, "fyi".into()),
                MailCmd::Set { id, state } => Op::Set(id, state),
                MailCmd::Rules { command } => match command.unwrap_or(MailRulesCmd::List) {
                    MailRulesCmd::List => Op::Rules,
                    MailRulesCmd::Add {
                        kind,
                        pattern,
                        action,
                        note,
                    } => Op::RuleAdd {
                        kind,
                        pattern,
                        action,
                        note,
                    },
                    MailRulesCmd::Rm { id } => Op::RuleRemove(id),
                },
                MailCmd::Triage {
                    on,
                    off,
                    model,
                    now,
                } => Op::Triage {
                    enabled: if on {
                        Some(true)
                    } else if off {
                        Some(false)
                    } else {
                        None
                    },
                    model,
                    now,
                },
                MailCmd::Draft {
                    id,
                    say,
                    all,
                    no_wait,
                } => Op::Draft {
                    id,
                    say,
                    all,
                    wait: !no_wait,
                },
                MailCmd::Drafts { model } => Op::Drafts { model },
                MailCmd::Embers {
                    ember,
                    view,
                    chars,
                    reset,
                } => Op::Embers {
                    ember,
                    view,
                    chars,
                    reset,
                },
            };
            let client = Client::with_url(home, url.clone())?;
            mail::run(&client, op, as_json).await?;
        }
        Cmd::Mine { command } => {
            let op = match command.unwrap_or(MineCmd::List) {
                MineCmd::List => mine::Op::List,
                MineCmd::Add { source, address } => mine::Op::Add { source, address },
                MineCmd::Remove { target } => mine::Op::Remove(target),
            };
            let client = Client::with_url(home, url.clone())?;
            mine::run(&client, op, as_json).await?;
        }
        Cmd::Channels { command } => {
            let client = Client::with_url(home, url.clone())?;
            channels::run(&client, command.unwrap_or(channels::Cmd::List), as_json).await?;
        }
        Cmd::Connections { command } => {
            let op = match command.unwrap_or(ConnectionsCmd::List) {
                ConnectionsCmd::List => connections::Op::List,
                ConnectionsCmd::Show { agent } => connections::Op::Show(agent),
                ConnectionsCmd::Sees { agent, switches } => connections::Op::Sees(agent, switches),
                ConnectionsCmd::Preview { agent } => connections::Op::Preview(agent),
                ConnectionsCmd::Add {
                    name,
                    client,
                    reach,
                    compartments,
                    switches,
                    role,
                    ask,
                    asks_per_day,
                    may_propose,
                    sign_in,
                    redirect_uri,
                } => {
                    let compartments = compartments
                        .as_deref()
                        .map(clearance::list)
                        .unwrap_or_default();
                    let reach = if compartments.is_empty() {
                        reach
                    } else {
                        "compartments".to_string()
                    };
                    connections::Op::Add(connections::AddSpec {
                        name,
                        client,
                        role,
                        reach,
                        compartments,
                        sees: switches.change()?,
                        ask,
                        asks_per_day,
                        may_propose,
                        sign_in,
                        redirect_uri,
                    })
                }
                ConnectionsCmd::Key {
                    agent,
                    ask,
                    asks_per_day,
                    may_propose,
                    new_client,
                } => connections::Op::Key {
                    agent,
                    ask,
                    asks_per_day,
                    may_propose,
                    new_client,
                },
                ConnectionsCmd::Revoke { agent, yes } => connections::Op::Revoke { agent, yes },
            };
            let client = Client::with_url(home, url.clone())?;
            connections::run(&client, op, as_json).await?;
        }
        Cmd::Orders { command } => {
            let op = match command.unwrap_or(OrdersCmd::List) {
                OrdersCmd::List => orders::Op::List,
                OrdersCmd::Show { order } => orders::Op::Show(order),
                OrdersCmd::Add { flags } => orders::Op::Add(flags.spec()),
                OrdersCmd::Edit { order, flags } => orders::Op::Edit(order, flags.spec()),
                OrdersCmd::Pause { order } => orders::Op::Pause(order),
                OrdersCmd::Resume { order } => orders::Op::Resume(order),
                OrdersCmd::RunNow { order } => orders::Op::RunNow(order),
                OrdersCmd::ApproveProcedure { order, commit, yes } => {
                    orders::Op::Approve { order, commit, yes }
                }
                OrdersCmd::InputsChanged { order } => orders::Op::InputsChanged(order),
                OrdersCmd::Rm { order, yes } => orders::Op::Remove { order, yes },
                OrdersCmd::Checks {
                    order,
                    checks,
                    clear,
                } => orders::Op::Checks {
                    order,
                    checks,
                    clear,
                },
            };
            let client = Client::with_url(home, url.clone())?;
            orders::run(&client, op, as_json).await?;
        }
        Cmd::Inbox {
            command,
            agent,
            held,
        } => {
            let op = match command {
                None => coordinate::Op::Inbox { agent, held },
                Some(InboxCmd::Read { id }) => coordinate::Op::Read(id),
                Some(InboxCmd::Ack { id }) => coordinate::Op::Ack(id),
                Some(InboxCmd::Approve { id }) => coordinate::Op::Decide { id, send: true },
                Some(InboxCmd::Refuse { id }) => coordinate::Op::Decide { id, send: false },
            };
            let client = Client::with_url(home, url.clone())?;
            coordinate::run(&client, op, as_json).await?;
        }
        Cmd::Send {
            to,
            text,
            thread,
            settles,
        } => {
            let op = coordinate::Op::Send {
                to,
                text: text.join(" "),
                thread,
                settles,
            };
            let client = Client::with_url(home, url.clone())?;
            coordinate::run(&client, op, as_json).await?;
        }
        Cmd::Board { command } => {
            let op = match command.unwrap_or(BoardCmd::List) {
                BoardCmd::List => coordinate::Op::Boards,
                BoardCmd::Show { name, before } => coordinate::Op::BoardShow { name, before },
                BoardCmd::New {
                    name,
                    compartment,
                    title,
                    scope,
                    text,
                } => coordinate::Op::BoardNew {
                    name,
                    compartment,
                    title,
                    scope,
                    text,
                },
                BoardCmd::Add {
                    name,
                    text,
                    section,
                } => coordinate::Op::BoardAdd {
                    name,
                    text: text.join(" "),
                    section,
                },
                BoardCmd::Decide { entry, action } => coordinate::Op::BoardDecide { entry, action },
                BoardCmd::Trim { name, before } => coordinate::Op::BoardTrim { name, before },
            };
            let client = Client::with_url(home, url.clone())?;
            coordinate::run(&client, op, as_json).await?;
        }
        Cmd::Repair {
            command,
            allow_older_nodes,
        } => {
            let op = match command {
                RepairCmd::Mail { apply, .. } => repair::Op::Mail { apply },
                RepairCmd::Calendar { files, apply, .. } => repair::Op::Calendar { files, apply },
                RepairCmd::Chatgpt { export, apply, .. } => {
                    local_only("repair chatgpt", &url)?;
                    repair::Op::Chatgpt { export, apply }
                }
                RepairCmd::Health { export, apply, .. } => {
                    local_only("repair health", &url)?;
                    repair::Op::Health { export, apply }
                }
                RepairCmd::Copies { apply, .. } => repair::Op::Copies { apply },
                RepairCmd::PhotoDays { apply, .. } => repair::Op::PhotoDays { apply },
                RepairCmd::List => repair::Op::List,
                RepairCmd::Undo { run, yes } => repair::Op::Undo { run, yes },
            };
            let client = Client::with_url(home, url.clone())?;
            repair::run(&client, op, as_json, allow_older_nodes).await?;
        }
        Cmd::Agents {
            command: AgentsCmd::Roster,
        } => {
            let client = Client::with_url(home, url.clone())?;
            supervision::roster(&client, as_json).await?;
        }
        Cmd::Agents {
            command: AgentsCmd::Tasks(which),
        } => {
            let client = Client::with_url(home, url.clone())?;
            agent_work::list(&client, &which, as_json).await?;
        }
        Cmd::Agents {
            command: AgentsCmd::Task { id },
        } => {
            let client = Client::with_url(home, url.clone())?;
            agent_work::show(&client, &id, as_json).await?;
        }
        Cmd::Agents {
            command: AgentsCmd::Stop { agent, why },
        } => {
            let client = Client::with_url(home, url.clone())?;
            supervision::stop(&client, &agent, why, as_json).await?;
        }
        Cmd::Agents {
            command: AgentsCmd::Start { agent },
        } => {
            let client = Client::with_url(home, url.clone())?;
            supervision::start(&client, &agent, as_json).await?;
        }
        Cmd::Agents {
            command: AgentsCmd::Accounts { command },
        } => {
            use accounts::Op;
            let op = match command.unwrap_or(AccountsCmd::List) {
                AccountsCmd::List => Op::List,
                AccountsCmd::Add { label } => Op::Add(label),
                AccountsCmd::Login { account } => Op::Login(account),
                AccountsCmd::Set {
                    account,
                    cap_5h,
                    cap_week,
                    on,
                    off,
                    models,
                    rename,
                } => Op::Set {
                    account,
                    cap_5h,
                    cap_week,
                    enabled: if on {
                        Some(true)
                    } else if off {
                        Some(false)
                    } else {
                        None
                    },
                    models: models.map(|m| {
                        m.split(',')
                            .map(|x| x.trim().to_string())
                            .filter(|x| !x.is_empty())
                            .collect()
                    }),
                    rename,
                },
                AccountsCmd::Move { account, to } => Op::Move(account, to),
                AccountsCmd::Remove { account, yes } => Op::Remove(account, yes),
                AccountsCmd::Check { account, usage } => Op::Check(account, usage),
                AccountsCmd::Switching { value } => {
                    Op::Setting("switching", accounts::on_off(&value)?)
                }
                AccountsCmd::Fallback { value } => {
                    Op::Setting("api_fallback", accounts::on_off(&value)?)
                }
                AccountsCmd::StopAtCap { value } => {
                    Op::Setting("stop_at_cap", accounts::on_off(&value)?)
                }
            };
            let client = Client::with_url(home, url.clone())?;
            accounts::run(&client, op, as_json).await?;
        }
        Cmd::Agents {
            command: AgentsCmd::Sees { agent, switches },
        } => {
            let client = Client::with_url(home, url.clone())?;
            sees::run(&client, &agent, &switches, as_json).await?;
        }
        Cmd::Agents {
            command: AgentsCmd::Preview { agent },
        } => {
            let client = Client::with_url(home, url.clone())?;
            sees::preview(&client, &agent, as_json).await?;
        }
        Cmd::Agents {
            command: AgentsCmd::Messages(which),
        } => {
            let client = Client::with_url(home, url.clone())?;
            messages::list(&client, &which, as_json).await?;
        }
        Cmd::Agents {
            command: AgentsCmd::Communicates { agent, change },
        } => {
            let client = Client::with_url(home, url.clone())?;
            messages::comms(&client, &agent, &change, as_json).await?;
        }
        Cmd::Agents {
            command:
                AgentsCmd::Tell {
                    agent,
                    words,
                    instead_of,
                },
        } => {
            let client = Client::with_url(home, url.clone())?;
            agent_memory::tell(&client, &agent, &words, instead_of.as_deref(), as_json).await?;
        }
        Cmd::Agents {
            command: AgentsCmd::Memory { agent, change },
        } => {
            let client = Client::with_url(home, url.clone())?;
            agent_memory::memory(&client, &agent, &change, as_json).await?;
        }
        Cmd::Agents {
            command:
                AgentsCmd::Clearance {
                    agent,
                    memory,
                    compartments,
                    talk,
                    boards,
                },
        } => {
            let change = clearance::Change {
                memory,
                compartments: compartments.as_deref().map(clearance::list),
                talk: talk.as_deref().map(clearance::list),
                boards: boards.as_deref().map(clearance::list),
            };
            let client = Client::with_url(home, url.clone())?;
            clearance::run(&client, agent, change, as_json).await?;
        }
        Cmd::Agents {
            command:
                AgentsCmd::Charter {
                    agent,
                    role,
                    strengths,
                    budget,
                    pause_at_budget,
                    read_commands,
                    ask,
                },
        } => {
            let change = charters::CharterChange {
                role,
                strengths: strengths.as_deref().map(clearance::list),
                budget: budget.as_deref().map(charters::budget).transpose()?,
                pause_at_budget: pause_at_budget
                    .as_deref()
                    .map(charters::switch)
                    .transpose()?,
                read_commands: read_commands.as_deref().map(clearance::list),
                ask: ask.as_deref().map(charters::switch).transpose()?,
            };
            let client = Client::with_url(home, url.clone())?;
            charters::charter(&client, agent, change, as_json).await?;
        }
        Cmd::Agents {
            command:
                AgentsCmd::Envelope {
                    agent,
                    network,
                    hosts,
                    write_paths,
                    secrets,
                    sandbox,
                    reset,
                },
        } => {
            let change = charters::EnvelopeChange {
                network,
                hosts: hosts.as_deref().map(clearance::list),
                write_paths: write_paths.as_deref().map(clearance::list),
                secrets: secrets.as_deref().map(clearance::list),
                sandbox: sandbox.as_deref().map(charters::switch).transpose()?,
                reset,
            };
            let client = Client::with_url(home, url.clone())?;
            charters::envelope(&client, agent, change, as_json).await?;
        }
        Cmd::Agents {
            command: AgentsCmd::Secret { command },
        } => {
            let op = match command.unwrap_or(RunSecretCmd::List) {
                RunSecretCmd::List => charters::SecretOp::List,
                RunSecretCmd::Set { name } => charters::SecretOp::Set(name),
                RunSecretCmd::Forget { name } => charters::SecretOp::Forget(name),
            };
            let client = Client::with_url(home, url.clone())?;
            charters::secret(&client, op, as_json).await?;
        }
        Cmd::Agents {
            command:
                AgentsCmd::Chain {
                    fetch_agent,
                    fetch,
                    agent,
                    task,
                    needs,
                },
        } => {
            let client = Client::with_url(home, url.clone())?;
            charters::chain(
                &client,
                charters::Chain {
                    fetch_agent,
                    fetch,
                    agent,
                    task,
                    needs: needs.as_deref().map(clearance::list).unwrap_or_default(),
                },
                as_json,
            )
            .await?;
        }
        Cmd::Agents {
            command: AgentsCmd::Recipes { command },
        } => {
            let client = Client::with_url(home, url.clone())?;
            let ask = |a: RecipeAsk| -> Result<recipes::Ask> {
                Ok(recipes::Ask {
                    fields: recipes::fields(&a.fields)?,
                    agent: a.agent,
                    order: a.order,
                    name: a.name,
                    tz: a.tz,
                })
            };
            match command {
                RecipesCmd::List => recipes::list(&client, as_json).await?,
                RecipesCmd::New {
                    title,
                    file,
                    private,
                } => recipes::create(&client, &title, &file, private, as_json).await?,
                RecipesCmd::Draft { recipe, ask: a } => {
                    recipes::draft(&client, &recipe, &ask(a)?, as_json).await?
                }
                RecipesCmd::Run {
                    recipe,
                    ask: a,
                    yes,
                } => recipes::run(&client, &recipe, &ask(a)?, yes, as_json).await?,
            }
        }
        Cmd::Agents {
            command: AgentsCmd::Tools { command },
        } => {
            let client = Client::with_url(home, url.clone())?;
            match command.unwrap_or(ToolsCmd::List) {
                ToolsCmd::List => tools::list(&client, as_json).await?,
                ToolsCmd::Add {
                    name,
                    command,
                    args,
                    classes,
                    network,
                    writes_workdir,
                    one_at_a_time,
                    no_sandbox,
                } => {
                    let server = serde_json::json!({
                        "name": name, "command": command, "args": args, "classes": classes,
                        "network": network, "writes_workdir": writes_workdir,
                        "one_at_a_time": one_at_a_time, "sandbox": !no_sandbox,
                    });
                    tools::add(&client, server, as_json).await?
                }
                ToolsCmd::Remove { name } => tools::remove(&client, &name, as_json).await?,
                ToolsCmd::Grant { agent, server } => {
                    tools::grant(&client, &agent, &server, true, as_json).await?
                }
                ToolsCmd::Revoke { agent, server } => {
                    tools::grant(&client, &agent, &server, false, as_json).await?
                }
            }
        }
        Cmd::Agents {
            command: AgentsCmd::Skills { command },
        } => {
            let client = Client::with_url(home, url.clone())?;
            match command {
                SkillsCmd::Grant { agent, skill } => {
                    tools::skill(&client, &agent, &skill, true, as_json).await?
                }
                SkillsCmd::Revoke { agent, skill } => {
                    tools::skill(&client, &agent, &skill, false, as_json).await?
                }
            }
        }
        Cmd::Agents {
            command: AgentsCmd::Checks { command },
        } => {
            let client = Client::with_url(home, url.clone())?;
            match command.unwrap_or(ChecksCmd::List) {
                ChecksCmd::List => recipes::checks(&client, as_json).await?,
                ChecksCmd::Answer {
                    task,
                    index,
                    answer,
                    note,
                } => {
                    recipes::answer(&client, &task, index, &answer, note.as_deref(), as_json)
                        .await?
                }
            }
        }
        Cmd::Ember { command } => match command {
            EmberCmd::Search {
                query,
                registry,
                cloud,
            } => {
                let reg = registry::Registry::connect(registry).await?;
                reg.search(&query.join(" "), cloud).await?;
            }
            EmberCmd::Info { name, registry } => {
                let reg = registry::Registry::connect(registry).await?;
                reg.info(&name).await?;
            }
            EmberCmd::Contributions { ember, search } => {
                let client = Client::with_url(home, url.clone())?;
                embers::contributions(&client, ember.as_deref(), search.as_deref(), as_json)
                    .await?;
            }
            EmberCmd::Adopt {
                ember,
                item,
                agents,
            } => {
                let client = Client::with_url(home, url.clone())?;
                embers::adopt(&client, &ember, &item, true, agents, as_json).await?;
            }
            EmberCmd::Unadopt { ember, item } => {
                let client = Client::with_url(home, url.clone())?;
                embers::adopt(&client, &ember, &item, false, vec![], as_json).await?;
            }
            EmberCmd::OwnKeys { add, remove } => {
                let client = Client::with_url(home, url.clone())?;
                embers::own_keys(&client, add, remove, as_json).await?;
            }
            EmberCmd::Install {
                name,
                version,
                registry,
                yes,
                grant,
                accept_changes,
                upgrade_host,
            } => {
                let client = Client::with_url(home, url.clone())?;
                if embers::is_path(&name) {
                    if version.is_some() {
                        anyhow::bail!("--version is for registry installs; a package's version is in its manifest");
                    }
                    let code = match embers::install_path(
                        &client,
                        embers::InstallArgs {
                            path: &name,
                            grant,
                            yes,
                            accept_changes,
                            upgrade_host,
                            as_json,
                            url: url.as_deref(),
                        },
                    )
                    .await
                    {
                        Ok(code) => code,
                        Err(e) if as_json => {
                            println!("{}", json!({"status": "error", "error": format!("{e:#}")}));
                            1
                        }
                        Err(e) => return Err(e),
                    };
                    if code != 0 {
                        use std::io::Write;
                        std::io::stdout().flush().ok();
                        std::process::exit(code);
                    }
                    return Ok(());
                }
                let opts = registry::Approve {
                    yes,
                    grant,
                    accept_changes,
                };
                let installed = async {
                    let reg = registry::Registry::connect(registry).await?;
                    reg.install(&client, &name, version, &opts, upgrade_host)
                        .await
                }
                .await;
                if let Ok(code) = installed {
                    if code != 0 {
                        std::process::exit(code);
                    }
                }
                installed.map(|_| ()).map_err(|e| {
                    if std::path::Path::new(&name).exists() {
                        anyhow::anyhow!(
                            "{e:#} (to install the folder or file here, write ./{name})"
                        )
                    } else {
                        e
                    }
                })?;
            }
            EmberCmd::Enable { name } => {
                let client = Client::with_url(home, url.clone())?;
                embers::set_enabled(&client, &name, true, as_json).await?;
            }
            EmberCmd::Disable { name } => {
                let client = Client::with_url(home, url.clone())?;
                embers::set_enabled(&client, &name, false, as_json).await?;
            }
            EmberCmd::Config {
                name,
                key,
                value,
                unset,
            } => {
                let client = Client::with_url(home, url.clone())?;
                embers::config(&client, &name, key, value, unset, as_json).await?;
            }
            EmberCmd::Update {
                name,
                check,
                registry,
                yes,
                grant,
                accept_changes,
            } => {
                let client = Client::with_url(home, url.clone())?;
                let reg = registry::Registry::connect(registry).await?;
                let opts = registry::Approve {
                    yes,
                    grant,
                    accept_changes,
                };
                let code = reg.update(&client, name, check, &opts).await?;
                if code != 0 {
                    std::process::exit(code);
                }
            }
            EmberCmd::Rollback {
                name,
                yes,
                grant,
                accept_changes,
            } => {
                let client = Client::with_url(home, url.clone())?;
                let code = embers::rollback(
                    &client,
                    &name,
                    embers::InstallArgs {
                        path: "",
                        grant,
                        yes,
                        accept_changes,
                        upgrade_host: false,
                        as_json,
                        url: url.as_deref(),
                    },
                )
                .await?;
                if code != 0 {
                    std::process::exit(code);
                }
            }
            EmberCmd::Pin { name } => {
                let client = Client::with_url(home, url.clone())?;
                embers::pin(&client, &name, true, as_json).await?;
            }
            EmberCmd::Unpin { name } => {
                let client = Client::with_url(home, url.clone())?;
                embers::pin(&client, &name, false, as_json).await?;
            }
            EmberCmd::Uninstall { name, yes } => {
                let client = Client::with_url(home, url.clone())?;
                registry::uninstall(&client, &name, yes, as_json).await?;
            }
            EmberCmd::Validate { path } => ops::ember_validate(&path)?,
            EmberCmd::Pack { path, out } => ops::ember_pack(&path, out)?,
            EmberCmd::Keygen { out } => {
                publish::keygen(&out.unwrap_or_else(publish::default_key_path), as_json)?
            }
            EmberCmd::Sign {
                package,
                key,
                publisher,
            } => publish::sign(
                &package,
                &key.unwrap_or_else(publish::default_key_path),
                publisher.as_deref(),
                as_json,
            )?,
            EmberCmd::Check => {
                let client = Client::with_url(home, url.clone())?;
                let res = client
                    .post("/v1/plugins/registry/check", &serde_json::json!({}))
                    .await?;
                if as_json {
                    println!("{res}");
                } else if res["checked"].as_bool() != Some(true) {
                    println!("not checked: {}", res["why"].as_str().unwrap_or("?"));
                } else {
                    let acted = res["acted"].as_array().cloned().unwrap_or_default();
                    if acted.is_empty() {
                        println!(
                            "✓ nothing installed here was removed from {}",
                            res["registry"].as_str().unwrap_or("the registry")
                        );
                    }
                    for a in acted {
                        println!(
                            "{} {} {} — {}",
                            if a["action"] == "blocked" {
                                "✗ blocked:"
                            } else {
                                "! withdrawn:"
                            },
                            a["name"].as_str().unwrap_or("?"),
                            a["version"].as_str().unwrap_or("?"),
                            a["reason"].as_str().unwrap_or("")
                        );
                    }
                }
            }
            EmberCmd::List => {
                let client = Client::with_url(home, url.clone())?;
                ops::ember_list(&client, as_json).await?;
            }
            EmberCmd::Logs { name, follow } => {
                local_only("ember logs", &url)?;
                ops::ember_logs(&name, follow)?
            }
        },
        Cmd::Notify { title, body } => {
            let client = Client::with_url(home, url.clone())?;
            ops::notify(&client, &title, body).await?;
        }
        Cmd::Logs { follow } => {
            local_only("logs", &url)?;
            ops::logs(follow)?
        }
        Cmd::Completions { shell } => {
            use clap::CommandFactory;
            let shell: clap_complete::Shell = shell
                .parse()
                .map_err(|_| anyhow::anyhow!("shell must be bash|zsh|fish"))?;
            clap_complete::generate(
                shell,
                &mut Cli::command(),
                "hearthloom",
                &mut std::io::stdout(),
            );
        }
    }
    Ok(())
}

/// `hearthloom source text <archive> [on|off]`.
async fn source_text(
    client: &Client,
    name: &str,
    value: Option<String>,
    as_json: bool,
) -> Result<()> {
    let path = format!("/v1/sources/virtual/{}/text", urlencode(name));
    let status = match value.as_deref() {
        None => client.get(&path, &[]).await?,
        Some("on") => client.post(&path, &json!({"on": true})).await?,
        Some("off") => client.post(&path, &json!({"on": false})).await?,
        Some(other) => anyhow::bail!("say on or off (not {other:?})"),
    };
    if as_json {
        println!("{status}");
        return Ok(());
    }
    let mb = |v: &Value| v.as_u64().map(|b| format!("{:.0} MB", b as f64 / 1e6));
    let messages = status["messages"].as_u64();
    println!(
        "{name}: {} messages",
        messages.map_or("?".into(), |n| n.to_string())
    );
    match (status["indexing"].as_bool(), status["progress"].as_object()) {
        (Some(true), Some(p)) => println!(
            "  text search: on — {} of {} messages indexed",
            p["done"], p["total"]
        ),
        (Some(true), None) => println!("  text search: on — starting"),
        _ => println!(
            "  text search: off{}",
            if status["setting"].is_null() {
                " (big archives wait for `on`)"
            } else {
                ""
            }
        ),
    }
    if let Some(size) = mb(&status["index_bytes"]) {
        println!("  index now: {size}");
    }
    let done = status["progress"]["done"].as_u64();
    let total = status["progress"]["total"].as_u64();
    if done.is_none() || done != total {
        if let Some(size) = mb(&status["projected_bytes"]) {
            println!("  with text: about {size} more (measured on real mail)");
        }
    }
    Ok(())
}

async fn handle_source(client: &Client, command: SourceCmd) -> Result<()> {
    match command {
        // routed in main (it needs --json)
        SourceCmd::Text { .. } | SourceCmd::Forget { .. } => {
            unreachable!("source text and forget are handled in main")
        }
        SourceCmd::Register {
            name,
            mount,
            adapter,
            trust,
            plain,
        } => {
            let adapter = adapter.unwrap_or_else(|| name.clone());
            let result = client
                .post(
                    "/v1/sources/virtual",
                    &json!({
                        "actor": "human:cli",
                        "name": name,
                        "adapter": adapter,
                        "config": {"mount": mount, "magic": !plain, "trust": trust},
                    }),
                )
                .await?;
            println!(
                "registered virtual source {} [{}] — handles: {}",
                result["registered"].as_str().unwrap_or(&name),
                result["adapter"].as_str().unwrap_or(&adapter),
                result["capabilities"],
            );
        }
        SourceCmd::Search { name, query, limit } => {
            let query = query.join(" ");
            let result = client
                .get(
                    &format!("/v1/sources/virtual/{}/search", urlencode(&name)),
                    &[("q", query.clone()), ("limit", limit.to_string())],
                )
                .await?;
            let hits = result["hits"].as_array().cloned().unwrap_or_default();
            if hits.is_empty() {
                println!("no matches in {name} for {query:?}.");
            }
            for hit in hits {
                println!(
                    "{}  {}",
                    hit["path"].as_str().unwrap_or("?"),
                    hit["snippet"].as_str().unwrap_or(""),
                );
            }
        }
        SourceCmd::Promote {
            name,
            path,
            kind,
            scope,
            budget,
        } => {
            let mut body = json!({"actor": "human:cli", "path": path});
            if let Some(kind) = kind {
                body["kind"] = json!(kind);
            }
            if let Some(scope) = scope {
                body["scope"] = json!(scope);
            }
            if let Some(budget) = budget {
                body["budget"] = json!(budget);
            }
            let result = client
                .post(
                    &format!("/v1/sources/virtual/{}/promote", urlencode(&name)),
                    &body,
                )
                .await?;
            match (
                result["episode"].as_str(),
                result["quarantined"].as_str(),
                result["existing"].as_bool().unwrap_or(false),
            ) {
                (Some(id), _, true) => println!("already materialized → episode {id}"),
                (Some(id), _, false) => println!("promoted → episode {id}"),
                (None, Some(id), _) => println!("untrusted → quarantined {id} (review to accept)"),
                _ => println!("{result}"),
            }
        }
    }
    Ok(())
}

async fn handle_intent(client: &Client, command: IntentCmd) -> Result<()> {
    match command {
        IntentCmd::Add { name, query } => {
            let query = query.join(" ");
            client
                .post(
                    "/v1/intents",
                    &json!({"actor": "human:cli", "name": name, "query": query}),
                )
                .await?;
            println!("watching for {query:?} as intent {name:?}");
        }
        IntentCmd::List => {
            let result = client.get("/v1/intents", &[]).await?;
            let intents = result["intents"].as_array().cloned().unwrap_or_default();
            if intents.is_empty() {
                println!("no intents. add one: hearthloom intent add <name> <query>");
            }
            for intent in intents {
                println!(
                    "{}  {:?}  ({} unseen)  last checked {}",
                    intent["name"].as_str().unwrap_or("?"),
                    intent["query"].as_str().unwrap_or("?"),
                    intent["unseen_matches"],
                    intent["last_checked"].as_str().unwrap_or("never"),
                );
            }
        }
        IntentCmd::Rm { name } => {
            client
                .delete(
                    &format!("/v1/intents/{}", urlencode(&name)),
                    &[("actor", "human:cli".into())],
                )
                .await?;
            println!("removed intent {name:?}");
        }
        IntentCmd::Matches { name, peek } => {
            let result = client
                .get(
                    &format!("/v1/intents/{}/matches", urlencode(&name)),
                    &[("mark_seen", (!peek).to_string())],
                )
                .await?;
            let matches = result["matches"].as_array().cloned().unwrap_or_default();
            if matches.is_empty() {
                println!("no matches yet.");
            }
            for m in matches {
                let episode = &m["episode"];
                println!(
                    "{}  [{}/{}]  {}{}",
                    episode["event_time"]
                        .as_str()
                        .map(|t| &t[..10])
                        .unwrap_or("????-??-??"),
                    episode["source"].as_str().unwrap_or("?"),
                    episode["kind"].as_str().unwrap_or("?"),
                    episode["title"].as_str().unwrap_or(""),
                    if m["seen"].as_bool().unwrap_or(false) {
                        ""
                    } else {
                        "  [new]"
                    },
                );
            }
        }
    }
    Ok(())
}

/// The `/v1/ingest/local` request for an mbox import. Every mbox import
/// runs daemon-side, where the archive is streamed in batches; empty label
/// lists keep everything but Spam/Trash.
fn mbox_ingest_body(
    file: &std::path::Path,
    scope: &Option<String>,
    include_labels: &[String],
    exclude_labels: &[String],
) -> Value {
    json!({
        "actor": "human:cli",
        "adapter": "mbox",
        "path": file.display().to_string(),
        "scope": scope,
        "include_labels": include_labels,
        "exclude_labels": exclude_labels,
    })
}

/// Ingest a TCC-protected source: parse locally when this shell has
/// access, otherwise ask the daemon to do it server-side.
async fn ingest_tcc_source(
    client: &Client,
    adapter: &str,
    path: Option<PathBuf>,
    scope: Option<String>,
) -> Result<()> {
    let local = match adapter {
        "imessage" => {
            let db = path.clone().unwrap_or_else(|| {
                PathBuf::from(std::env::var("HOME").unwrap_or_default())
                    .join("Library/Messages/chat.db")
            });
            hearthloom_adapters::imessage::ingest(&db, scope.as_deref())
        }
        "photos" => {
            let library = match path.clone() {
                Some(library) => library,
                None => hearthloom_adapters::photos::default_library()?,
            };
            hearthloom_adapters::photos::ingest(&library, scope.as_deref())
        }
        other => anyhow::bail!("not a TCC adapter: {other}"),
    };
    match local {
        Ok(drafts) => {
            println!("parsed {} episodes locally", drafts.len());
            let mut totals = (0u64, 0u64);
            for chunk in drafts.chunks(500) {
                let report = client
                    .post(
                        "/v1/ingest",
                        &json!({"actor": format!("adapter:{adapter}"), "episodes": chunk}),
                    )
                    .await?;
                totals.0 += report["episodes_new"].as_u64().unwrap_or(0);
                totals.1 += report["episodes_existing"].as_u64().unwrap_or(0);
            }
            println!(
                "ingested: {} new episodes ({} already present)",
                totals.0, totals.1
            );
            Ok(())
        }
        Err(err) => {
            let message = format!("{err:#}");
            let tcc = message.contains("authorization denied")
                || message.contains("Operation not permitted")
                || message.contains("unable to open");
            if !tcc {
                return Err(err);
            }
            eprintln!("(this shell lacks disk access — asking the daemon to ingest instead)");
            let result = client
                .post(
                    "/v1/ingest/local",
                    &json!({
                        "actor": "human:cli",
                        "adapter": adapter,
                        "path": path.map(|p| p.display().to_string()),
                        "scope": scope,
                    }),
                )
                .await?;
            println!(
                "daemon ingested {}: {} parsed, {} new episodes ({} already present)",
                adapter, result["parsed"], result["episodes_new"], result["episodes_existing"]
            );
            Ok(())
        }
    }
}

async fn handle_identity(client: &Client, command: IdentityCmd) -> Result<()> {
    match command {
        IdentityCmd::Claim {
            kind,
            value,
            entity,
            scope,
        } => {
            let result = client
                .post(
                    "/v1/identity/claim",
                    &json!({
                        "actor": "human:cli",
                        "entity": entity,
                        "kind": kind,
                        "value": value,
                        "scope": scope,
                    }),
                )
                .await?;
            match result["outcome"].as_str() {
                Some("attached") => println!("attached {kind}={value} to {entity}"),
                Some("already_yours") => println!("{kind}={value} already resolves to {entity}"),
                Some("merged_from") => println!(
                    "{kind}={value} belonged to {:?} — merged into {entity} (merge {}; revert with `hearthloom identity revert`)",
                    result["merged_entity"]["name"].as_str().unwrap_or("?"),
                    result["merge_id"].as_str().unwrap_or("?"),
                ),
                _ => println!("{result}"),
            }
        }
        IdentityCmd::Reviews => {
            let result = client.get("/v1/reviews", &[]).await?;
            let pending = result["pending"].as_array().cloned().unwrap_or_default();
            if pending.is_empty() {
                println!("no pending reviews.");
            }
            for item in pending {
                println!(
                    "{}  {} ({})  ≟  {} ({})  — {}",
                    item["id"].as_str().unwrap_or("?"),
                    item["entity_a"]["name"].as_str().unwrap_or("?"),
                    item["entity_a"]["entity_type"].as_str().unwrap_or("?"),
                    item["entity_b"]["name"].as_str().unwrap_or("?"),
                    item["entity_b"]["entity_type"].as_str().unwrap_or("?"),
                    item["reason"].as_str().unwrap_or(""),
                );
            }
        }
        IdentityCmd::Resolve {
            review_id,
            same,
            distinct,
        } => {
            if same == distinct {
                anyhow::bail!("pass exactly one of --same or --distinct");
            }
            let result = client
                .post(
                    &format!("/v1/reviews/{review_id}"),
                    &json!({
                        "actor": "human:cli",
                        "resolution": if same { "same" } else { "distinct" },
                    }),
                )
                .await?;
            if let Some(merge_id) = result["merge_id"].as_str() {
                println!("merged (merge {merge_id})");
            } else {
                println!("marked {}", if same { "same" } else { "distinct" });
            }
        }
        IdentityCmd::Merge { loser, into } => {
            // Direct merge is a claim in disguise: fetch ids via dossiers.
            let winner = client
                .get(&format!("/v1/entity/{}", urlencode(&into)), &[])
                .await?;
            let loser_dossier = client
                .get(&format!("/v1/entity/{}", urlencode(&loser)), &[])
                .await?;
            let result = client
                .post(
                    "/v1/identity/merge",
                    &json!({
                        "actor": "human:cli",
                        "winner": winner["entity"]["id"],
                        "loser": loser_dossier["entity"]["id"],
                    }),
                )
                .await?;
            println!(
                "merged {loser} into {into} (merge {})",
                result["merge_id"].as_str().unwrap_or("?")
            );
        }
        IdentityCmd::Merges => {
            let result = client.get("/v1/merges", &[]).await?;
            for merge in result["merges"].as_array().cloned().unwrap_or_default() {
                println!(
                    "{}  {}  {} ← {}  {}{}",
                    merge["id"].as_str().unwrap_or("?"),
                    merge["merged_at"].as_str().unwrap_or(""),
                    merge["winner"]["name"].as_str().unwrap_or("?"),
                    merge["loser_name"].as_str().unwrap_or("?"),
                    merge["reason"].as_str().unwrap_or(""),
                    if merge["reverted_at"].is_string() {
                        "  [reverted]"
                    } else {
                        ""
                    },
                );
            }
        }
        IdentityCmd::Revert { merge_id } => {
            client
                .post(
                    &format!("/v1/merges/{merge_id}/revert"),
                    &json!({"actor": "human:cli"}),
                )
                .await?;
            println!("reverted merge {merge_id}");
        }
    }
    Ok(())
}

fn print_recall(result: &Value) {
    if let Some(episodes) = result["episodes"].as_array() {
        // Day view (objects with nested entities) or plain episode lists.
        for episode in episodes {
            let title = episode["title"].as_str().unwrap_or("");
            let time = episode["event_time"].as_str().unwrap_or("");
            let source = episode["source"].as_str().unwrap_or("?");
            let kind = episode["kind"].as_str().unwrap_or("?");
            println!("{time}  [{source}/{kind}]  {title}");
            if let Some(entities) = episode["entities"].as_array() {
                for entity in entities {
                    if let (Some(name), Some(etype), Some(role)) =
                        (entity[0].as_str(), entity[1].as_str(), entity[2].as_str())
                    {
                        println!("    {role}: {name} ({etype})");
                    }
                }
            }
            println!("    id: {}", episode["id"].as_str().unwrap_or(""));
        }
        if episodes.is_empty() {
            println!("no episodes.");
        }
    }
    if let Some(edges) = result["valid_edges"].as_array() {
        if !edges.is_empty() {
            println!("\nedges valid this day:");
            for edge in edges {
                println!(
                    "  {} —{}→ {}",
                    edge["src"]["name"].as_str().unwrap_or("?"),
                    edge["relation"].as_str().unwrap_or("?"),
                    edge["dst"]["name"].as_str().unwrap_or("?"),
                );
            }
        }
    }
}

fn print_dossier(dossier: &Value) {
    println!(
        "{} ({}, scope: {})",
        dossier["entity"]["name"].as_str().unwrap_or("?"),
        dossier["entity"]["entity_type"].as_str().unwrap_or("?"),
        dossier["entity"]["scope"].as_str().unwrap_or("?"),
    );
    if let Some(attributes) = dossier["attributes"].as_array() {
        for attribute in attributes {
            if let (Some(kind), Some(value)) = (attribute[0].as_str(), attribute[1].as_str()) {
                println!("  {kind}: {value}");
            }
        }
    }
    if let Some(edges) = dossier["edges"].as_array() {
        if !edges.is_empty() {
            println!("\nrelations:");
        }
        for edge in edges {
            let arrow = if edge["direction"] == "out" {
                "→"
            } else {
                "←"
            };
            println!(
                "  {arrow} {} {} ({} citing episodes)",
                edge["relation"].as_str().unwrap_or("?"),
                edge["other"]["name"].as_str().unwrap_or("?"),
                edge["provenance"].as_array().map(Vec::len).unwrap_or(0),
            );
        }
    }
    println!("\ncited by {} episodes; recent:", dossier["episode_count"]);
    for episode in dossier["recent_episodes"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        println!(
            "  {}  [{}]  {}  ({})",
            episode[3]
                .as_str()
                .map(|t| &t[..10])
                .unwrap_or("????-??-??"),
            episode[1].as_str().unwrap_or("?"),
            episode[2].as_str().unwrap_or(""),
            episode[0].as_str().unwrap_or(""),
        );
    }
}

/// Percent-encode a path segment (entity names may contain spaces).
fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// Commands that read this machine's files can't act on another node:
/// say so instead of quietly working on this one.
fn local_only(what: &str, url: &Option<String>) -> Result<()> {
    if let Some(url) = url {
        anyhow::bail!(
            "{what} works on this machine only, so it can't use --url ({url}): run it on that node's machine"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An mbox import with no label filter is the daemon's streamed run
    /// too: everything but Spam/Trash, by the archive's full path.
    #[test]
    fn test_an_unfiltered_mbox_import_is_streamed_daemon_side() {
        let cli = Cli::try_parse_from(["hearthloom", "ingest", "mbox", "mail.mbox"]).unwrap();
        let Cmd::Ingest {
            source:
                IngestCmd::Mbox {
                    file,
                    scope,
                    include_labels,
                    exclude_labels,
                },
        } = cli.command
        else {
            panic!("not an mbox import");
        };
        assert!(include_labels.is_empty() && exclude_labels.is_empty());
        let full = std::env::temp_dir().join(&file);
        let body = mbox_ingest_body(&full, &scope, &include_labels, &exclude_labels);
        assert_eq!(body["adapter"], "mbox");
        assert_eq!(body["path"], full.display().to_string());
        assert_eq!(body["include_labels"], json!([]));
        assert_eq!(body["exclude_labels"], json!([]));
    }

    #[test]
    fn test_inbox_send_and_board_parse() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from(["hearthloom"].iter().chain(args)).map(|c| (c.command, c.json))
        };
        let Ok((
            Cmd::Inbox {
                command: None,
                held: true,
                ..
            },
            true,
        )) = parse(&["inbox", "--held", "--json"])
        else {
            panic!("bare `inbox` lists");
        };
        let Ok((
            Cmd::Inbox {
                command: Some(InboxCmd::Approve { id }),
                ..
            },
            _,
        )) = parse(&["inbox", "approve", "am_1"])
        else {
            panic!("not an approve");
        };
        assert_eq!(id, "am_1");
        let Ok((
            Cmd::Send {
                to, text, settles, ..
            },
            _,
        )) = parse(&["send", "writer-agent", "the", "draft", "--settles"])
        else {
            panic!("not a send");
        };
        assert_eq!(
            (to.as_str(), text.join(" ").as_str(), settles),
            ("writer-agent", "the draft", true)
        );
        let Ok((
            Cmd::Board {
                command:
                    Some(BoardCmd::New {
                        name, compartment, ..
                    }),
            },
            _,
        )) = parse(&[
            "board",
            "new",
            "release-board",
            "--compartment",
            "area:work",
        ])
        else {
            panic!("not a new board");
        };
        assert_eq!(
            (name.as_str(), compartment.as_str()),
            ("release-board", "area:work")
        );
        assert!(
            parse(&["board", "new", "release-board"]).is_err(),
            "a board needs its compartment"
        );
        let Ok((Cmd::Board { command: None }, _)) = parse(&["board"]) else {
            panic!("bare `board` lists");
        };
    }

    #[test]
    fn test_mine_takes_a_source_and_an_address_or_an_id() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from(["hearthloom"].iter().chain(args)).map(|c| (c.command, c.json))
        };
        let Ok((Cmd::Mine { command: None }, false)) = parse(&["mine"]) else {
            panic!("bare `mine` lists");
        };
        let Ok((
            Cmd::Mine {
                command: Some(MineCmd::Add { source, address }),
            },
            true,
        )) = parse(&["mine", "add", "git", "git@host.example:me/repo", "--json"])
        else {
            panic!("not an add");
        };
        assert_eq!(
            (source.as_str(), address.as_str()),
            ("git", "git@host.example:me/repo")
        );
        for target in [&["os_1"][..], &["substack", "me.substack.com"]] {
            let args: Vec<&str> = ["mine", "remove"].iter().chain(target).copied().collect();
            let Ok((
                Cmd::Mine {
                    command: Some(MineCmd::Remove { target: got }),
                },
                _,
            )) = parse(&args)
            else {
                panic!("not a remove");
            };
            assert_eq!(got, target);
        }
        assert!(parse(&["mine", "remove"]).is_err());
        assert!(parse(&["mine", "remove", "a", "b", "c"]).is_err());
    }

    #[test]
    fn test_orders_list_by_default_and_take_their_flags() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from(["hearthloom"].iter().chain(args)).map(|c| (c.command, c.json))
        };
        let Ok((Cmd::Orders { command: None }, false)) = parse(&["orders"]) else {
            panic!("bare `orders` lists");
        };
        let Ok((
            Cmd::Orders {
                command: Some(OrdersCmd::Add { flags }),
            },
            true,
        )) = parse(&[
            "orders",
            "add",
            "--agent",
            "Keeper",
            "--name",
            "fetch-listings",
            "--objective",
            "Collect the new listings.",
            "--every-hours",
            "6",
            "--procedure",
            "bin/listings.sh",
            "--json",
        ])
        else {
            panic!("not an add");
        };
        let spec = flags.spec();
        assert_eq!(spec.every_hours, Some(6));
        assert_eq!(spec.procedure.as_deref(), Some("bin/listings.sh"));
        let Ok((
            Cmd::Orders {
                command: Some(OrdersCmd::ApproveProcedure { order, commit, yes }),
            },
            _,
        )) = parse(&["orders", "approve-procedure", "or_1", "--commit", "abc123"])
        else {
            panic!("not an approval");
        };
        assert_eq!(
            (order.as_str(), commit.as_deref(), yes),
            ("or_1", Some("abc123"), false)
        );
        for args in [
            &["orders", "run-now", "or_1"][..],
            &["orders", "pause", "or_1"],
            &["orders", "resume", "or_1"],
            &["orders", "rm", "or_1", "--yes"],
            &["orders", "show", "daily-digest"],
            &["orders", "edit", "or_1", "--no-trigger"],
            &["orders", "inputs-changed", "or_1"],
        ] {
            assert!(parse(args).is_ok(), "{args:?}");
        }
    }

    #[test]
    fn test_a_repair_is_a_dry_run_unless_applied() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from(["hearthloom"].iter().chain(args)).map(|c| (c.command, c.json))
        };
        for args in [&["repair", "mail"][..], &["repair", "mail", "--dry-run"]] {
            let Ok((
                Cmd::Repair {
                    command: RepairCmd::Mail { apply: false, .. },
                    ..
                },
                false,
            )) = parse(args)
            else {
                panic!("{args:?} is a dry run");
            };
        }
        let Ok((
            Cmd::Repair {
                command: RepairCmd::Mail { apply: true, .. },
                ..
            },
            true,
        )) = parse(&["repair", "mail", "--apply", "--json"])
        else {
            panic!("--apply applies");
        };
        assert!(parse(&["repair", "mail", "--apply", "--dry-run"]).is_err());
        let Ok((
            Cmd::Repair {
                command:
                    RepairCmd::Calendar {
                        files,
                        apply: false,
                        ..
                    },
                ..
            },
            _,
        )) = parse(&["repair", "calendar", "--file", "a.ics", "--file", "b.ics"])
        else {
            panic!("not a calendar repair");
        };
        assert_eq!(files, [PathBuf::from("a.ics"), PathBuf::from("b.ics")]);
        assert!(
            parse(&["repair", "calendar"]).is_err(),
            "a calendar repair names its files"
        );
        // an undo explains itself unless --yes
        for (args, confirmed) in [
            (&["repair", "undo", "rp_1"][..], false),
            (&["repair", "undo", "rp_1", "--yes"], true),
        ] {
            let Ok((
                Cmd::Repair {
                    command: RepairCmd::Undo { run, yes },
                    ..
                },
                _,
            )) = parse(args)
            else {
                panic!("not an undo");
            };
            assert_eq!((run.as_str(), yes), ("rp_1", confirmed), "{args:?}");
        }
        // applying past older nodes is asked for by name, on any repair
        for (args, allowed) in [
            (&["repair", "mail", "--apply"][..], false),
            (&["repair", "mail", "--apply", "--allow-older-nodes"], true),
            (
                &["repair", "--allow-older-nodes", "copies", "--apply"],
                true,
            ),
        ] {
            let Ok((
                Cmd::Repair {
                    allow_older_nodes, ..
                },
                _,
            )) = parse(args)
            else {
                panic!("{args:?}");
            };
            assert_eq!(allow_older_nodes, allowed, "{args:?}");
        }
    }

    /// The export repairs name their export and are dry runs unless
    /// applied; `copies` and `photo-days` take no file.
    #[test]
    fn test_the_export_and_record_repairs_parse() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from(["hearthloom"].iter().chain(args)).map(|c| (c.command, c.json))
        };
        let Ok((
            Cmd::Repair {
                command:
                    RepairCmd::Chatgpt {
                        export,
                        apply: false,
                        ..
                    },
                ..
            },
            _,
        )) = parse(&["repair", "chatgpt", "--export", "chatgpt.zip"])
        else {
            panic!("a chatgpt dry run");
        };
        assert_eq!(export, PathBuf::from("chatgpt.zip"));
        assert!(
            parse(&["repair", "chatgpt"]).is_err(),
            "a chatgpt repair names its export"
        );
        let Ok((
            Cmd::Repair {
                command: RepairCmd::Health { apply: true, .. },
                ..
            },
            true,
        )) = parse(&[
            "repair",
            "health",
            "--export",
            "export.zip",
            "--apply",
            "--json",
        ])
        else {
            panic!("an applied health repair");
        };
        assert!(parse(&["repair", "health"]).is_err());
        for (args, applied) in [
            (&["repair", "copies"][..], false),
            (&["repair", "copies", "--apply"], true),
            (&["repair", "photo-days", "--dry-run"], false),
            (&["repair", "photo-days", "--apply"], true),
        ] {
            let Ok((Cmd::Repair { command, .. }, _)) = parse(args) else {
                panic!("{args:?}");
            };
            match command {
                RepairCmd::Copies { apply, .. } | RepairCmd::PhotoDays { apply, .. } => {
                    assert_eq!(apply, applied, "{args:?}")
                }
                _ => panic!("{args:?}"),
            }
        }
        assert!(parse(&["repair", "copies", "--apply", "--dry-run"]).is_err());
    }
}
