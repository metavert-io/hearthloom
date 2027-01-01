// messages.js — what agents told you (Agents → Messages, and a tab on each agent's page), and how each
// is asked to communicate. The server decides what this viewer may see and names every moment (core
// store/agent_log.rs). A line sent on to a messaging channel says what became of it (channels.js).
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) =>
  ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
const marked = (s) => esc(s).replace(/⟦U\+[0-9A-F]+⟧/g, (m) => `<mark class="unseen">${m}</mark>`);

const MOMENTS = [["finished", "Finished"], ["didnt_finish", "Didn't finish"], ["needs_you", "Needs you"],
  ["started", "Started"], ["note", "Note"]];
const TAG = { finished: "tag-ok", didnt_finish: "tag-bad", needs_you: "tag-now" };
const SHOWN = 240;

/// What became of it in each channel; being kept here goes without saying.
const went = (m) => (m.delivery || []).filter((d) => d.label).map((d) =>
  `<p class="meta log-went${d.state === "failed" ? " is-failed" : ""}">${esc(d.label)}${d.why ? `: ${marked(d.why)}` : ""}</p>`).join("");

/// One message. `agent` false on that agent's own page.
export function logRow(m, when = (t) => t, agent = true) {
  const text = m.text || "";
  const long = [...text].length > SHOWN + 60 || text.split("\n").length > 4;
  const start = [...text.replace(/\s+/g, " ")].slice(0, SHOWN).join("");
  const open = m.moment === "needs_you" && m.waiting;
  return `<article class="log-line" data-log="${esc(m.id)}">
    <p class="log-head"><span class="zone-tag ${m.moment === "needs_you" && !open ? "" : TAG[m.moment] || ""}">${esc(m.label)}</span>
      ${agent ? `<a href="#/agents/${encodeURIComponent(m.agent.id)}/messages">${esc(m.agent.name)}</a>` : ""}
      <time class="meta" datetime="${esc(m.at)}">${esc(when(m.at))}</time></p>
    ${m.about ? `<p class="log-about">${marked(m.about)}</p>` : ""}
    ${!text ? "" : long ? `<details class="log-text"><summary>${marked(start)}… <span class="log-more">Show all</span></summary><div>${marked(text)}</div></details>`
      : `<p class="log-text">${marked(text)}</p>`}
    ${m.hidden ? `<p class="agent-hidden">⚠ ${m.hidden} hidden character${m.hidden === 1 ? "" : "s"}, shown as ⟦U+…⟧</p>` : ""}
    ${m.report ? `<a class="section-link" href="#/search/${encodeURIComponent(m.report)}">Whole report</a>` : ""}
    ${m.message ? `<button class="linkish log-whole" data-message="${esc(m.message)}">Whole message</button>` : ""}
    ${m.moment !== "needs_you" ? "" : open ? `<a class="section-link" href="#/agents/decisions">Decide</a>` : `<span class="meta">No longer waiting</span>`}
    ${m.only_open ? `<p class="meta">${esc(m.only_open)}</p>` : ""}
    ${went(m)}
  </article>`;
}

/// The list with its filters; `wireLog` fills it. `agent` names one (its own page), else `agents` can be
/// chosen from.
export function logSection(agent, agents = []) {
  const pick = (cls, name, all, options) => `<select class="${cls}" aria-label="${name}"><option value="">${all}</option>${
    options.map(([v, label]) => `<option value="${esc(v)}">${esc(label)}</option>`).join("")}</select>`;
  return `<section class="agent-log" data-log-of="${esc(agent || "")}">
    <div class="log-filters">${agent ? "" : pick("log-agent", "Agent", "All agents", agents.map((a) => [a.id, a.name]))}
      ${pick("log-moment", "Moment", "All messages", MOMENTS)}
      ${agent ? "" : `<a class="section-link" href="#/integrations/slack">Get these in Slack</a>`}</div>
    <div class="log-lines" aria-live="polite"><p class="meta">Loading…</p></div>
    <button class="btn btn-quiet log-earlier" hidden>Earlier messages</button></section>`;
}

const chosen = {};

/// Put the whole of a message that was cut short in its place.
async function whole(button, api) {
  const line = button.closest(".log-line");
  button.disabled = true;
  try {
    const { message } = await api(`/v1/agents/messages/${encodeURIComponent(button.dataset.message)}`);
    line.querySelector(".log-text").outerHTML = `<p class="log-text">${marked(message.body)}</p>`;
    button.remove();
  } catch (err) {
    button.disabled = false;
    button.textContent = `Couldn't load it: ${err.message}. Try again`;
  }
}

export function wireLog(body, { api, when }) {
  body.querySelectorAll("[data-log-of]").forEach((el) => {
    const agent = el.dataset.logOf;
    const kept = chosen[agent] ||= { agent: "", moment: "" };
    const lines = el.querySelector(".log-lines");
    const earlier = el.querySelector(".log-earlier");
    const who = el.querySelector(".log-agent");
    const moment = el.querySelector(".log-moment");
    if (who) { who.value = kept.agent; if (who.value !== kept.agent) who.value = kept.agent = ""; }
    moment.value = kept.moment;
    let turn = 0;
    const fill = async (offset = 0) => {
      const mine = ++turn;
      const query = new URLSearchParams({ limit: "30", offset: String(offset) });
      if (agent || kept.agent) query.set("agent", agent || kept.agent);
      if (kept.moment) query.set("moment", kept.moment);
      earlier.disabled = true;
      try {
        const page = await api(`/v1/agents/log?${query}`);
        if (mine !== turn) return;
        const rows = page.messages.map((m) => logRow(m, when, !agent)).join("");
        if (offset) lines.insertAdjacentHTML("beforeend", rows);
        else lines.innerHTML = rows || `<p class="meta">${kept.moment || kept.agent ? "No messages like this."
          : `No messages yet. You'll see here when ${agent ? "it" : "an agent"} finishes, can't finish or needs you.`}</p>`;
        if (page.stopped) lines.insertAdjacentHTML("beforeend", `<p class="meta">Older messages weren't looked through. Choose an agent, or unlock the vault.</p>`);
        lines.querySelectorAll(".log-whole").forEach((b) => { b.onclick = () => whole(b, api); });
        earlier.hidden = page.next_offset == null;
        earlier.onclick = () => fill(page.next_offset);
      } catch (err) {
        if (mine !== turn) return;
        const failed = `<p class="meta" role="alert">Couldn't load the messages: ${esc(err.message)} <button class="linkish log-again">Try again</button></p>`;
        if (offset) lines.insertAdjacentHTML("beforeend", failed); else lines.innerHTML = failed;
        lines.querySelectorAll(".log-again").forEach((b) => { b.onclick = () => { b.closest("p").remove(); fill(offset); }; });
      }
      earlier.disabled = false;
    };
    if (who) who.onchange = () => { kept.agent = who.value; fill(); };
    moment.onchange = () => { kept.moment = moment.value; fill(); };
    fill();
  });
}

/// The newest message, for an agent's card.
export function newestLine(id, m) {
  return m ? `<dt>Message</dt><dd class="log-newest"><a href="#/agents/${encodeURIComponent(id)}/messages">${esc(m.label)}${m.line ? `: ${esc(m.line)}` : ""}</a></dd>` : "";
}

const DETAIL = { short: "Short", normal: "Normal", full: "Everything" };

/// The choices in one line; the server sends the names of the moments with them.
function commsLine(comms) {
  const on = comms.choices.moments.filter((m) => comms.moments.includes(m.id)).map((m) => m.label.toLowerCase());
  return `${DETAIL[comms.detail]} detail · ${on.join(", ") || "only its own notes"}${comms.note ? " · your note" : ""}`;
}

/// The note on style from before Memory: shown only while it has words, and gone once saved empty.
function noteRow(comms, id) {
  const memory = `<a href="#/agents/${encodeURIComponent(id)}/memory">Memory</a>`;
  if (!comms.note) return `<p class="meta comms-note">How should it write? Tell it in ${memory}.</p>`;
  return `<div class="comms-row comms-note"><label><span>An earlier note</span>
      <textarea class="comms-text" rows="3" maxlength="${Number(comms.choices.note_chars)}">${esc(comms.note)}</textarea></label>
      <p class="meta">To tell it more, use ${memory}.</p></div>`;
}

/// HOW AN AGENT COMMUNICATES: its owner's choices.
export function commsSection(comms, id) {
  if (!comms) return "";
  const c = comms.choices;
  return `<details class="agent-comms" data-comms-of="${esc(id)}"><summary>How it communicates
      <span class="meta comms-sum">${esc(commsLine(comms))}</span></summary>
    <label class="comms-row"><span>Detail</span><select class="comms-detail">${c.detail.map((d) =>
      `<option value="${esc(d)}" ${d === comms.detail ? "selected" : ""}>${esc(DETAIL[d] || d)}</option>`).join("")}</select></label>
    <fieldset class="comms-row"><legend>Tell me when it</legend>${c.moments.map((m) =>
      `<label><input type="checkbox" class="comms-moment" value="${esc(m.id)}" ${comms.moments.includes(m.id) ? "checked" : ""}> ${esc(m.label.toLowerCase())}</label>`).join("")}</fieldset>
    ${noteRow(comms, id)}
    <button class="btn comms-save">Save</button>
    <p class="meta">It shapes how reports are written, never what the agent may do.</p>
    <p class="meta comms-said" role="status" hidden></p></details>`;
}

export function wireComms(body, { apiPost }) {
  body.querySelectorAll("[data-comms-of]").forEach((el) => {
    const button = el.querySelector(".comms-save");
    const said = el.querySelector(".comms-said");
    button.onclick = async () => {
      button.disabled = true;
      const note = el.querySelector(".comms-text");
      try {
        const saved = await apiPost("/v1/agents/comms", { id: el.dataset.commsOf, comms: {
          detail: el.querySelector(".comms-detail").value,
          moments: [...el.querySelectorAll(".comms-moment:checked")].map((b) => b.value),
          ...(note ? { note: note.value } : {}),
        } });
        said.textContent = "Saved. It follows this from its next run.";
        said.hidden = false;
        el.querySelector(".comms-sum").textContent = commsLine(saved.comms);
        if (!saved.comms.note) el.querySelector(".comms-note").outerHTML = noteRow(saved.comms, el.dataset.commsOf);
      } catch (err) { said.textContent = err.message; said.hidden = false; }
      button.disabled = false;
    };
  });
}
