# Your agents' messages, in your own Slack

Hearthloom keeps what your agents tell you on Agents → Messages. It can also
send those messages to you in Slack, through a small Slack app that you make
in your own workspace. Nothing passes through a server of ours: the node you
set it up on talks to Slack itself.

It only sends for now. Answering an agent, or approving something, from Slack
isn't there yet: every message has a link back to Hearthloom.

## Set it up

You need a Slack workspace where you may install apps. Do this on the node
that is always on. Open **☰ → Integrations → Slack**, with your vault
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
```

## What it sends, and where

- **What your agents tell you.** Which moments there are (finished, needs you,
  and so on) is set on each agent's page, under how it communicates.
- **One thread for each job.** Later messages about it go in that thread. One
  that says it finished, didn't finish or needs you shows in the conversation
  too.
- **To your direct messages**, or a private channel with only you and the bot
  in it. Each agent can have a place of its own. Before sending, Hearthloom
  asks Slack who is there. If anyone else is, it sends nothing there and says
  why; what goes elsewhere is still sent.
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

## When something goes wrong

Each message on Agents → Messages says whether it was sent, is waiting, or
wasn't sent and why.

| | |
|---|---|
| The node is off, or Slack can't be reached | Messages wait up to 24 hours. They are tried again by themselves. |
| Slack says to slow down | Hearthloom waits as long as Slack asks. |
| The connection broke while sending | Hearthloom looks in Slack for the message before it sends it again. If Slack doesn't show one that did arrive, you may get it twice. If Slack doesn't let it look, it isn't sent again, and after 23 hours the page says that it isn't known whether it arrived. Later messages about the same job wait until then; the others go on. |
| One message, or one place, fails | It is tried again on its own. Your other messages go on. |
| Slack no longer takes the tokens | It stops and says so. Press **Connect again** on the Slack card, or run `hearthloom channels connect slack`, and enter new ones. With the same app, your pairing, places and settings stay. Tokens of another app or workspace begin afresh: you pair it again. |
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
| `chat:write` | send the messages |
| `im:read`, `groups:read` | see who is in a conversation before sending to it |
| `im:history`, `groups:history` | receive the pairing code, and check whether a message arrived |
| `connections:write` (app token) | receive the code without a public address |

It reads only conversations it is in. It can't read your other channels, and
it can't join one by itself.
