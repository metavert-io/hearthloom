// The whole way to a messaging channel and back, with a real daemon and CLI against the stand-in for Slack
// (crates/hearthloom-daemon/examples/fake-slack.rs). Nothing leaves this machine: the data home, HOME, key and
// ports are throwaway ones, and it stops only what it started.
//
//   cargo build -p hearthloom-cli && cargo build -p hearthloom-daemon --example fake-slack
//   BIN=target/debug node tests/channels/run.mjs
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const bin = path.resolve(process.env.BIN || path.join(root, "target/debug"));
// put together, never written out whole: a secret scanner can't tell a made-up one from a real one
export const BOT = ["xoxb", "invented"].join("-"), APP = ["xapp", "invented"].join("-");
const OWNER = "U0OWNER", BOT_USER = "U0BOT", DM = "D0OWNER";
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

const freePort = () => new Promise((done) => {
  const s = net.createServer().listen(0, "127.0.0.1", () => { const { port } = s.address(); s.close(() => done(port)); });
});

export async function until(what, look, ms = 60000) {
  for (const end = Date.now() + ms; Date.now() < end; await sleep(200)) {
    const got = await look();
    if (got) return got;
  }
  throw new Error(`waited too long: ${what}`);
}

/// A stand-in for an AI provider: it keeps what it is asked, and answers with `says`.
async function startModel() {
  const model = { asked: [], says: "It renews in March." };
  const server = http.createServer(async (req, res) => {
    let body = "";
    for await (const part of req) body += part;
    res.setHeader("content-type", "application/json");
    if (!req.url.endsWith("/chat/completions")) { res.end(JSON.stringify({ object: "list", data: [{ id: "invented" }] })); return; }
    const messages = JSON.parse(body).messages;
    model.asked.push(messages.map((m) => (typeof m.content === "string" ? m.content : JSON.stringify(m.content))).join("\n"));
    res.end(JSON.stringify({ id: "1", model: "invented", usage: { prompt_tokens: 10, completion_tokens: 5 },
      choices: [{ index: 0, finish_reason: "stop", message: { role: "assistant", content: JSON.stringify({ answer: model.says, citations: [] }) } }] }));
  }).listen(0, "127.0.0.1");
  await new Promise((done) => server.once("listening", done));
  model.base = `http://127.0.0.1:${server.address().port}/v1`;
  model.stop = () => { server.closeAllConnections(); server.close(); };
  return model;
}

/// A stand-in for Slack and a node of its own, with its vault open.
export async function start() {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "hearthloom-channels-"));
  const started = [];
  const fakePort = await freePort(), port = await freePort();
  const env = { PATH: "/usr/bin:/bin", HOME: home, HEARTHLOOM_HOME: path.join(home, "data"), HEARTHLOOM_HOST: "127.0.0.1",
    HEARTHLOOM_PORT: String(port), HEARTHLOOM_EMBEDDINGS: "off", HEARTHLOOM_MASTER_KEY: "a throwaway key for this test",
    HEARTHLOOM_SLACK_API_URL: `http://127.0.0.1:${fakePort}/api` };
  const run = (file, args, log) => {
    const out = fs.openSync(path.join(home, log), "a");
    const child = spawn(path.join(bin, file), args, { env, stdio: ["ignore", out, out] });
    started.push(child);
    return child;
  };
  const stopped = (child) => child.exitCode !== null || child.signalCode !== null;
  const json = async (url, body, headers = {}) => {
    const answer = await fetch(url, body === undefined ? { headers } : { method: "POST", body: JSON.stringify(body),
      headers: { "content-type": "application/json", ...headers } });
    const text = await answer.text();
    if (!answer.ok) throw new Error(`${answer.status} ${text}`);
    return text ? JSON.parse(text) : null;
  };
  const base = `http://127.0.0.1:${port}`;
  const node = {
    home, base,
    log: () => fs.readFileSync(path.join(home, "daemon.log"), "utf8"),
    api: (at, body, headers) => json(base + at, body, headers),
    slack: (body) => json(`http://127.0.0.1:${fakePort}/control`, body),
    posts: async () => (await node.slack()).posts,
    channel: async () => (await node.api("/v1/channels")).channels[0].channel,
    /// The CLI, with `input` on its stdin.
    cli: (args, input = "") => new Promise((done) => {
      const child = spawn(path.join(bin, "hearthloom"), ["--json", "channels", ...args], { env, stdio: "pipe" });
      let out = "", err = "";
      child.stdout.on("data", (d) => { out += d; });
      child.stderr.on("data", (d) => { err += d; });
      child.on("close", (code) => done({ code, out, err }));
      child.stdin.end(input);
    }),
    async boot() {
      node.daemon = run("hearthloom", ["daemon", "run"], "daemon.log");
      // five minutes: macOS looks a newly built program over before it first runs
      await until("the daemon", () => {
        if (stopped(node.daemon)) throw new Error(node.log());
        return fetch(`${base}/health`).then((r) => r.ok, () => false);
      }, 300000);
      await node.api("/v1/vault", { actor: "human:dashboard", action: "unlock", minutes: 60 });
    },
    async kill(signal) { node.daemon.kill(signal); await until("the daemon's end", () => stopped(node.daemon)); },
    /// Something to answer with. Saving it ends the daemon, which starts again.
    async think() {
      node.model = await startModel();
      await node.api("/v1/integrations/anthropic", { actor: "human:dashboard", provider: "custom", base_url: node.model.base,
        low: "invented", medium: "invented", high: "invented" });
      await until("the daemon's end", () => stopped(node.daemon));
      await node.boot();
    },
    async stop() {
      node.model?.stop();
      for (const child of started) if (!stopped(child)) child.kill("SIGTERM");
      await until("the end", () => started.every(stopped));
      fs.rmSync(home, { recursive: true, force: true });
    },
  };
  try {
    run(path.join("examples", "fake-slack"), [String(fakePort)], "slack.log");
    await until("the stand-in", () => node.slack().then(() => true, () => false));
    await node.boot();
    // an agent Hearthloom never runs: it only tells the owner things
    const made = await node.api("/v1/agents/connections", { name: "Scout", client: "claude_code", reach: "all" });
    const key = made.key.secret;
    node.scout = made.connection.id;
    let n = 0;
    node.tell = async (text) => {
      const got = await node.api("/mcp", { jsonrpc: "2.0", id: ++n, method: "tools/call",
        params: { name: "tasks", arguments: { mode: "tell", text } } },
        { authorization: `Bearer ${key}`, accept: "application/json, text/event-stream" });
      assert.ok(got.result && !got.result.isError, JSON.stringify(got));
    };
  } catch (err) { await node.stop(); throw err; }
  return node;
}

export async function connectAndPair(node) {
  const connected = await node.cli(["connect", "slack"], `${APP}\n${BOT}\n`);
  assert.equal(connected.code, 0, connected.err);
  const pairing = await node.api("/v1/channels/slack/pair", {});
  await until("the socket", async () => (await node.slack()).open === 1);
  await node.slack({ direct: { person: "U0OTHER", text: "AAAA-AAAA" } });
  await node.slack({ direct: { person: OWNER, text: pairing.code } });
  await until("pairing", async () => (await node.channel()).status === "paired");
}

async function main() {
  const node = await start();
  const step = (what) => console.log(`ok  ${what}`);
  const sent = async (words) => (await node.posts()).filter((p) => JSON.stringify(p).includes(words));
  const arrives = (words, ms) => until(words, async () => (await sent(words)).length > 0, ms);
  try {
    // tokens: from stdin only, and a wrong one is told without repeating it
    const wrong = await node.cli(["connect", "slack"], "hunter2-invented\n");
    assert.notEqual(wrong.code, 0);
    assert.ok(!(wrong.out + wrong.err).includes("hunter2"));
    await connectAndPair(node);
    await until("the socket closes", async () => (await node.slack()).open === 0);
    await until("the answer", async () => (await node.posts()).length === 1);
    step("paired by the code, and the socket closed");

    await node.tell("the lighthouse is dark");
    await arrives("A note from Scout");
    assert.equal((await sent("lighthouse")).length, 0);
    const set = await node.cli(["set", "slack", "--memory", "all"]);
    assert.equal(set.code, 0, set.err);
    await node.tell("the lighthouse is lit");
    await arrives("lighthouse is lit");
    step("only a line and a link until the owner clears it, then the words");

    await node.slack({ fail: "status:500" });
    await node.tell("the first try fails");
    await arrives("first try fails");
    step("retried after an error");

    await node.slack({ fail: "rate:4" });
    const asked = Date.now();
    await node.tell("the harbour is busy");
    await arrives("harbour is busy");
    assert.ok(Date.now() - asked >= 4000, "it didn't wait");
    step("waited as long as Slack asked");

    // taken by Slack, the answer lost, and the daemon killed before it could know
    await node.slack({ fail: "swallow" });
    await node.tell("the ferry has left");
    await arrives("ferry has left");
    await node.kill("SIGKILL");
    await node.boot();
    await until("it knows", async () => {
      const c = await node.channel();
      return c.waiting === 0 && c.status === "paired";
    });
    await node.tell("the ferry is back");
    await arrives("ferry is back");
    assert.equal((await sent("ferry has left")).length, 1);
    step("killed in between, and nothing sent twice");

    const place = await node.cli(["set", "slack", "--agent-place", `${node.scout}=C0SCOUT`]);
    assert.equal(place.code, 0, place.err);
    const open = await node.cli(["set", "slack", "--agent-place", `${node.scout}=C0TEAM`]);
    assert.notEqual(open.code, 0);
    await node.tell("in its own channel");
    await arrives("in its own channel");
    assert.equal((await sent("in its own channel"))[0].channel, "C0SCOUT");
    await node.slack({ members: { channel: "C0SCOUT", people: [BOT_USER, OWNER, "U0OTHER"] } });
    // what was seen of its readers counts for two minutes; a restart looks again
    await node.kill("SIGTERM");
    await node.boot();
    await node.tell("not for others");
    const held = await until("it stops", async () => { const c = await node.channel(); return c.problem && c; });
    assert.match(held.problem.why, /1 other person/);
    assert.equal((await sent("not for others")).length, 0);
    const back = await node.cli(["set", "slack", "--agent-place", `${node.scout}=`]);
    assert.equal(back.code, 0, back.err);
    await arrives("not for others");
    assert.equal((await sent("not for others"))[0].channel, DM);
    step("held back while someone else could read it");

    // a question in Slack: off until it is turned on, then answered once, in its thread
    await node.think();
    assert.equal((await node.slack()).open, 0, "nothing listens before");
    const on = await node.cli(["answer", "slack", "on"]);
    assert.equal(on.code, 0, on.err);
    assert.equal(JSON.parse(on.out).channels[0].channel.answers.on, true);
    await until("the receiver", async () => (await node.slack()).open === 1);
    const asks = async (text, thread = null, person = OWNER) => (await node.slack({ write: { person, text, thread } })).ts;
    const answerTo = (ts) => until("an answer", async () => (await node.posts()).find((p) => p.thread_ts === ts && !JSON.stringify(p).includes("Looking…")));
    await asks("let me in", null, "U0OTHER");
    const first = await asks("when does the berth contract renew?");
    assert.match(JSON.stringify((await answerTo(first)).blocks), /It renews in March\./);
    assert.equal(node.model.asked.length, 1, "the other person's wasn't read");
    await until("the sign to go", async () => (await node.slack()).deleted.length === 1);
    assert.equal((await sent("Looking…")).length, 0);
    await node.slack({ again: true });
    await node.kill("SIGKILL");
    await node.boot();
    await until("the receiver", async () => (await node.slack()).open === 1);
    await node.slack({ again: true });
    node.model.says = "The harbour master.";
    await asks("and who signs it?", first);
    await until("the follow-up", async () => (await sent("The harbour master.")).length === 1);
    assert.equal(node.model.asked.length, 2, "the first wasn't asked again");
    assert.match(node.model.asked[1], /It renews in March\./);
    // a reply under what an agent told is about that
    const about = (await sent("first try fails"))[0];
    node.model.says = "Scout said so.";
    await asks("what was this about?", about.ts);
    await until("the reply", async () => (await sent("Scout said so.")).length === 1);
    assert.match(node.model.asked[2], /the first try fails/);
    assert.ok(!node.log().includes("who signs it") && !node.log().includes("harbour master"), "in the log");
    assert.equal((await node.cli(["answer", "slack", "off"])).code, 0);
    await until("the socket closes", async () => (await node.slack()).open === 0);
    step("a question answered once in its thread, a follow-up, and a reply under an agent's message");

    await node.slack({ revoked: true });
    await node.tell("on the new tokens");
    await until("the refusal", async () => (await node.channel()).problem?.tokens);
    assert.match((await node.cli(["list"])).out, /"tokens":true/);
    await node.slack({ revoked: false });
    const again = await node.cli(["connect", "slack"], `${APP}\n${BOT}\n`);
    assert.equal(again.code, 0, again.err);
    assert.match(JSON.parse(again.out).said, /as they were/);
    await arrives("on the new tokens");
    step("new tokens of the same app: still paired, and it goes on");

    const log = await node.api("/v1/agents/log?limit=50");
    assert.ok(log.messages.every((m) => m.delivery.some((d) => d.label === "Sent to Slack")), JSON.stringify(log.messages, null, 1));
    const unpaired = await node.cli(["unpair", "slack"]);
    assert.equal(unpaired.code, 0, unpaired.err);
    const before = (await node.posts()).length;
    await node.tell("to nobody");
    await sleep(7000);
    assert.equal((await node.posts()).length, before);
    assert.notEqual((await node.cli(["test", "slack"])).code, 0);
    step("unpaired: nothing more is sent");

    await node.slack({ team: "T0HARBOUR" });
    const elsewhere = await node.cli(["connect", "slack"], `${APP}\n${BOT}\n`);
    assert.match(JSON.parse(elsewhere.out).said, /another workspace/);
    assert.equal((await node.channel()).status, "connected");
    step("tokens of another workspace: said, and to be paired again");

    const sealed = path.join(node.home, "data/channels/slack.sealed");
    assert.ok(fs.existsSync(sealed));
    assert.equal((await node.cli(["disconnect", "slack", "--yes"])).code, 0);
    assert.ok(!fs.existsSync(sealed));
    const everything = (dir) => fs.readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
      e.isDirectory() ? everything(path.join(dir, e.name)) : e.isFile() ? [path.join(dir, e.name)] : []);
    for (const file of everything(node.home)) {
      const text = fs.readFileSync(file, "latin1");
      assert.ok(!text.includes(BOT) && !text.includes(APP), `a token is in ${file}`);
    }
    step("disconnected: the tokens are gone, and were never in a file or a log");
  } catch (err) {
    console.error(node.log().split("\n").slice(-30).join("\n"));
    throw err;
  } finally { await node.stop(); }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) await main();
