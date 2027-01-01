# Your agents' messages, in your own Slack

Hearthloom keeps what your agents tell you on Agents → Messages. It can also
send those messages to you in Slack, through a small Slack app that you make
in your own workspace. Nothing passes through a server of ours: the node you
set it up on talks to Slack itself.

You can ask questions there too, once you turn that on, and an agent with a
channel of its own answers you there. Approving something is still done in
Hearthloom: every message has a link.

## Set it up

You need a Slack workspace where you may install apps. Do this on the node
that is always on. Open **☰ → Integrations → Slack** (or **Add a connection → Slack** the first time), with your vault
unlocked, and press **Set up**.

**1. Make the app**

1. Press **Create the Slack app**. Slack opens with everything filled in.
   Pick your workspace and press Create.
2. Press **Install to Workspace**, then Allow. Copy the **Bot User OAuth
   Token** (it begins `xoxb-`).
3. Under **Basic Information → App-Level Tokens**, make a token with the
   scope `connections:write`. Copy it (it begins `xapp-`).
4. Paste both into Hearthloom and press **Connect**.

Leave token rotation off in Slack: it can't be turned off again, and
Hearthloom doesn't use it.

**2. Pair it with you**

Press **Show the code**. In Slack, open Hearthloom under Apps and send it the
code as a message. The code works once, for ten minutes.

**3. Choose what it may show**

Until you choose, every message is one line and a link. Choose, save, and
press **Send a test**.

In a shell the same steps are:

```
hearthloom channels setup slack      # the link, and where the tokens are
hearthloom channels connect slack    # asks for the two tokens
hearthloom channels pair slack       # shows the code and waits for it
hearthloom channels set slack --memory all
hearthloom channels test slack
hearthloom channels answer slack on  # answer what you ask there
```

## What it sends, and where

- **What your agents tell you.** Which moments there are (finished, needs you,
  and so on) is set on each agent's page, under how it communicates.
- **One thread for each job.** Later messages about it go in that thread. One
  that says it finished, didn't finish or needs you shows in the conversation
  too.
- **To your direct messages**, or a private channel with only you and the bot
  in it. Each agent can have [a channel of its own](#an-agents-own-channel).
  Before sending, Hearthloom asks Slack who is there. If anyone else is, it
  sends nothing there and says why; what goes elsewhere is still sent.
- **As much as you allow.** What it may show has the same choices as an
  agent's access to your memory. Anything else arrives as one line and a link.
  Requests for your OK, and messages between agents, always do. Nothing from
  your vault is sent or counted, not even that there is something. That a run
  ended is sent once its report is filed, since only then is it known whether
  it belongs in your vault.
- **Never in your quiet hours.** What comes then waits until they end. They
  stay in the time zone you set them in, which the page shows, until you
  change them.

The link needs the node's own https address, `HEARTHLOOM_DASHBOARD_URL`, and
works where you can reach it. Without one, the message says where to look
instead.

What Slack holds follows Slack's rules, not yours: it isn't in your export,
Hearthloom doesn't delete it after 30 days, and unpairing leaves it there.

## Ask from Slack

Turn on **Answer me in Slack** on the Slack card, with your vault unlocked.
It is off until you do. Then write to the bot, or reply in one of its threads,
and Ask answers there.

- **In the same thread.** It says "Looking…", and then that goes and the
  answer comes as a new message, so your phone tells you. Ask again in the
  thread and it knows what was said before. Reply under an agent's message and
  that job is what you are asking about: "why did it fail?" works.
- **Only you.** It answers the person it was paired with, in direct messages,
  or in a thread the bot began in a private channel you chose. In an agent's
  own channel, anything you write counts. It asks Slack
  who is there before it reads a question and again before it answers. Anyone
  else gets no answer, and neither do other bots.
- **No more than you allow.** It can look up the memories this channel may
  show, and nothing from your vault, not even that something is there. Notes,
  tasks, agents and their jobs, sources read in place and AI usage each have a
  switch on the card. Only what agents report is on at first. Right before an
  answer goes, all it was made from is checked again. If you show less by then,
  put some of it in the vault, or it can't be checked (a file that is gone),
  you get a line and a link instead.
- **It only reads.** It can't start, approve, send or change anything. If you
  ask for work, it says where in Hearthloom to hand it on. In an agent's own
  channel you can do two things more, described below.
- **What others wrote is only read.** Text you quote, paste as code or
  forward, a message or file shown in yours, and a link's preview, is marked as
  someone else's. It can't tell
  Ask what to do. Files aren't read.
- **Now or not at all.** Each message is answered at most once. One that is
  more than five minutes old when it arrives, or was written while this was
  off or paused, isn't answered. Up to four questions wait their turn; after
  that it asks you to wait. Editing a message asks nothing new.

Your quiet hours hold messages from your agents, not answers to you. An answer
that takes longer than a minute and a half ends with what was found. A long
one is cut, with a link to the whole of it.

Answers use the AI provider of the node that sends, and count in AI usage as
"Ask · from Slack".

**What is kept.** Questions and answers are in Ask's history on the node that
sends, and not in any log. They are deleted 7 days after the last question in
the thread; an export or backup made before then still holds them. If you carry a conversation on in Ask, it stays
like your others. Hearthloom also remembers which messages it has answered, by
their numbers in Slack, for as long. Slack keeps its own copy.

**While it is on**, the node keeps a connection open to Slack, which it opens
itself; nothing can reach it from outside. Turning it off, pausing, unpairing
or disconnecting closes it. Turning it off needs no vault.

In a shell:

```
hearthloom channels answer slack on
hearthloom channels answer slack --on notes,tasks --off usage
hearthloom channels answer slack off
```

## An agent's own channel

Give an agent a private channel, and that is where you two talk. It writes its
messages there, and while **Answer me in Slack** is on, it answers what you
write there, in a thread or not.

1. In Slack, make a private channel with only you in it, like `#scout`, and
   write `/invite @Hearthloom` in it.
2. In Hearthloom, with your vault unlocked, open the agent's page →
   **Messages** → **Choose one**. Pick the channel and save.

That page then says whether the agent answers there, and if not, why. The Slack
card has the same choice for every agent: **What it shows, where and when** →
**Give an agent its own channel**.

- **It answers as itself.** It knows what it is for, what you told it, and its
  own jobs and messages. Of everything else it reads only what both the channel
  and the agent may. Write outside a thread within an hour, and it goes on from
  what was last said there.
- **It keeps what you tell it.** Say "From now on, sign with A.H." and it goes
  by that, in its jobs too. It shows what it kept, always in your own words.
  Reply `undo` to take the last thing back, and `undo` again to put it back. If
  it would keep only a part of what you wrote, or drop something you told it
  before, it asks first: reply `keep` or `forget`. Written outside a thread, all
  three are about the last thing said in the channel within a day. To leave no
  doubt, write `remember:` and then the words, at most 600 characters. They are
  kept word for word. All of it is on the agent's Memory tab. What you quote or
  forward is never kept.
- **Work waits for your OK.** Ask it to do something, and it puts up a job.
  Nothing starts until you approve it in Hearthloom, whatever the agent's rules
  say. What comes of it is told in the same thread.
- **The agent itself isn't started to answer.** Hearthloom answers for it, with
  the AI provider of the node that sends, wherever the agent lives.
- **When it doesn't answer.** If the agent is stopped or switched off, or its
  channel may show nothing, you are told so, and only `remember:` and `undo`
  still work. A channel that two agents
  share, or that all of them write to, is nobody's own: there Ask answers, in the
  bot's threads. A connected app is asked in its own app.

In a shell:

```
hearthloom channels places slack     # the private channels it is in
hearthloom channels set slack --agent-place ag_1a2b3c=C0123
hearthloom channels                  # says who answers where, or why not
```

## When something goes wrong

Each message on Agents → Messages says whether it was sent, is waiting, or
wasn't sent and why.

| | |
|---|---|
| The node is off, or Slack can't be reached | Messages wait up to 24 hours. They are tried again by themselves. If it can't listen for your questions for about a minute, the card says so until it can. |
| Slack says to slow down | Hearthloom waits as long as Slack asks, with messages and with answers. |
| The connection broke while sending | Hearthloom looks in Slack for the message before it sends it again. If Slack doesn't show one that did arrive, you may get it twice. If Slack doesn't let it look, it isn't sent again, and after 23 hours the page says that it isn't known whether it arrived. Later messages about the same job wait until then; the others go on. |
| One message, or one place, fails | It is tried again on its own. Your other messages go on. |
| Slack no longer takes the tokens | It stops and says so. Press **Connect again** on the Slack card, or run `hearthloom channels connect slack`, and enter new ones. With the same app, your pairing, places and settings stay. Tokens of another app or workspace begin afresh: you pair it again. |
| It says "That didn't work" | The AI provider gave no answer. Ask again in a while. |
| It says "I was cut off" | Hearthloom was restarted, or couldn't reach Slack, before it had an answer. Ask again. |
| It says it couldn't send the answer | Slack was out of reach for half an hour, or didn't take it. The link opens the answer in Hearthloom. The card shows a problem while it lasts. |
| You ask and nothing comes | See that **Answer me in Slack** is on, that the card shows no problem, and that no one else can read the channel. In a private channel that isn't one agent's own, reply in a thread the bot began: under an agent's message, or under a test of the last 7 days. |
| An agent doesn't answer in its channel | The Messages tab on its page says why. |
| Someone joined the private channel | Nothing is sent there until they leave or you choose another place. You can always change the settings to show less. |

**Pause** sends nothing until you resume; what comes meanwhile stays in
Hearthloom and isn't sent later. **Unpair** forgets who you are in Slack.
**Disconnect** deletes the tokens from this node. The app stays in Slack until
you delete it there, at api.slack.com/apps.

## Several nodes

One node sends: the one where you entered the tokens. They are encrypted in
its own files, and are never shown, synced or exported. The others show which
node that is. If it is gone for good, open the Slack card on another node and
choose to send from there; you enter the tokens again.

## What the app may do in Slack

| scope | why |
|---|---|
| `chat:write` | send the messages, and take away its own "Looking…" |
| `im:read`, `groups:read` | see who is in a conversation before sending to it |
| `im:history`, `groups:history` | receive the pairing code and, if you turn it on, your questions; check whether a message arrived |
| `connections:write` (app token) | receive them without a public address |

These are the same whether answering is on or off. It reads only conversations it is in. It can't read your other channels, and
it can't join one by itself.
