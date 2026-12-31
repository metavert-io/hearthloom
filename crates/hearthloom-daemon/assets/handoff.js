// handoff.js — give a Desk to-do to an agent. The owner picks one, or lets Ask choose; the choice
// is remembered with the to-do on the server, so it is the default on every device.
import { containDialog } from "/assets/dialogs.js";
import { agentMark } from "/assets/supervision.js";

const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) =>
  ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

export const loadHandoffs = (api) => api("/v1/tasks/handoffs");

const UNDER_WAY = ["choosing", "given", "needs_you", "queued", "running"];

// Where a handed-over to-do stands: words, tone, and where a click goes.
function standing(h) {
  const who = h.agent || "The agent";
  const work = h.agent_id ? `#/agents/${encodeURIComponent(h.agent_id)}` : "#/agents";
  return {
    choosing: ["Ask is choosing an agent…", "", ""],
    given: ["Handed over", "", work],
    needs_you: [`${who} needs you`, "tag-now", "#/agents/decisions"],
    queued: [`${who}: waiting to start`, "", `${work}/work`],
    running: [`${who} is working on it`, "tag-ok", `${work}/work`],
    done: [`${who} finished: see the result`, "tag-ok", `${work}/results`],
    failed: h.agent ? [`${who} couldn't finish`, "tag-bad", `${work}/results`] : ["Ask couldn't finish", "tag-bad", ""],
    refused: [`${who} isn't allowed to`, "tag-bad", `${work}/results`],
    cancelled: [`${who}: stopped`, "", `${work}/results`],
    answered: ["Ask replied instead: read it", "tag-now", "ask"],
    no_agent: ["No agent fits this", "tag-bad", "#/agents/add"],
  }[h.state] || [h.state, "", work];
}

/// The hand-over controls of one to-do's row: where it stands, and the button that gives it.
export function handoffControls(task, data) {
  if (task.kind === "workout") return "";
  const h = data?.tasks?.[task.id];
  const [text, tone, link] = h ? standing(h) : [];
  const chip = !h ? "" : link === "ask"
    ? `<button class="zone-tag ${tone} handoff-ask" data-ask="${esc(h.ask_id)}">${esc(text)}</button>`
    : link ? `<a class="zone-tag ${tone}" href="${esc(link)}">${esc(text)}</a>`
      : `<span class="zone-tag ${tone}">${esc(text)}</span>`;
  const give = h && UNDER_WAY.includes(h.state) ? "" : `<button class="give-btn" data-give="${esc(task.id)}"
    title="Give this to an agent" aria-label="Give to an agent: ${esc(task.description.slice(0, 80))}">${agentMark}</button>`;
  return `<span class="handoff" data-handoff="${esc(task.id)}">${chip}${give}</span>`;
}

const words = (task) => {
  const items = task.kind === "checklist" ? (task.payload?.items || []).filter((i) => !i.done) : [];
  return task.description + items.map((i) => `\n- ${i.text ?? i.label ?? i.name ?? ""}`).join("");
};

/// Wire every row under `host`, and keep the ones under way current while it is on screen.
export function wireHandoffs(host, tasks, data, { api, apiPost }) {
  const byId = new Map(tasks.map((t) => [t.id, t]));
  let timer;
  const wire = () => {
    host.querySelectorAll("[data-give]").forEach((b) => {
      b.onclick = async () => {
        if (await openGive(byId.get(b.dataset.give), { api, apiPost })) refresh();
      };
    });
    host.querySelectorAll(".handoff-ask").forEach((b) => {
      b.onclick = (e) => {
        e.stopPropagation(); // the Ask panel closes on a click outside it
        window.dispatchEvent(new CustomEvent("hearthloom-open-ask", { detail: b.dataset.ask }));
      };
    });
  };
  const again = () => {
    clearTimeout(timer);
    if ([...byId.keys()].some((id) => UNDER_WAY.includes(data?.tasks?.[id]?.state))) timer = setTimeout(refresh, 5000);
  };
  const refresh = async () => {
    if (!host.isConnected) return;
    try { data = await loadHandoffs(api); } catch { /* keep what's shown; the next look tries again */ }
    if (!host.isConnected) return;
    host.querySelectorAll("[data-handoff]").forEach((el) => {
      const html = handoffControls(byId.get(el.dataset.handoff), data);
      const now = document.createElement("template");
      now.innerHTML = html;
      if (now.content.firstChild.isEqualNode(el)) return;
      const focused = el.contains(document.activeElement);
      const fresh = now.content.firstChild;
      el.replaceWith(fresh);
      if (focused) fresh.querySelector("a, button")?.focus();
    });
    wire();
    again();
  };
  wire();
  again();
}

/// The dialog. Resolves true once the to-do was handed over.
export async function openGive(task, { api, apiPost }) {
  const overlay = document.createElement("div");
  overlay.className = "confirm-overlay";
  overlay.innerHTML = `<div class="confirm-card give-card"><h3>Give this to an agent</h3><p>Loading your agents…</p></div>`;
  document.body.append(overlay);
  return new Promise((resolve) => {
    let release = () => {};
    const close = (given) => { overlay.remove(); release(); resolve(given === true); };
    release = containDialog(overlay, close, "Give this to an agent");
    overlay.onclick = (e) => { if (e.target === overlay) close(); };
    loadHandoffs(api).then((data) => {
      if (!overlay.isConnected) return;
      const choices = [{ id: "ask", name: "Let Ask choose", cannot: data.ask.cannot,
        about: "Ask looks up what the task needs, picks the agent that fits, and briefs it. It takes a minute or so." },
      ...data.agents.map((a) => ({ ...a, about: [a.role, a.node].filter(Boolean).join(" · ") }))];
      const able = choices.filter((c) => !c.cannot);
      const chosen = able.find((c) => c.id === data.last) || able[0];
      overlay.innerHTML = `<form class="confirm-card give-card"><h3>Give this to an agent</h3>
        <label class="give-label" for="give-words">What to do</label>
        <textarea id="give-words" rows="3" maxlength="4000" required>${esc(words(task))}</textarea>
        <fieldset><legend class="give-label">Who should do it</legend>
        ${choices.map((c) => `<label class="give-choice${c.cannot ? " off" : ""}">
          <input type="radio" name="give-to" value="${esc(c.id)}" ${c === chosen ? "checked" : ""} ${c.cannot ? "disabled" : ""}>
          <span><b>${esc(c.name)}</b><small>${esc(c.cannot || c.about)}</small></span></label>`).join("")}</fieldset>
        ${data.agents.length ? "" : `<p>You have no agents yet. <a href="#/agents/add">Add one</a></p>`}
        <p>The agent's own rules still apply, so it may ask for your OK. The task stays on your Desk until you tick it off.</p>
        <p class="give-error" role="alert" hidden></p>
        <div class="confirm-actions"><button type="button" class="btn btn-quiet give-cancel">Cancel</button>
          <button class="btn give-ok" ${chosen ? "" : "disabled"}></button></div></form>`;
      const form = overlay.querySelector("form");
      const ok = form.querySelector(".give-ok");
      const picked = () => choices.find((c) => c.id === form.querySelector('[name="give-to"]:checked')?.value);
      const label = () => { const c = picked(); ok.textContent = !c || c.id === "ask" ? "Let Ask choose" : `Give to ${c.name}`; };
      label();
      form.onchange = label;
      form.querySelector(".give-cancel").onclick = () => close();
      form.querySelector("a")?.addEventListener("click", () => close());
      (form.querySelector('[name="give-to"]:checked') || form.querySelector(".give-cancel")).focus();
      form.onsubmit = async (e) => {
        e.preventDefault();
        ok.disabled = true;
        try {
          await apiPost(`/v1/tasks/${encodeURIComponent(task.id)}/give`,
            { to: picked().id, request: form.querySelector("textarea").value });
          close(true);
        } catch (err) {
          const said = form.querySelector(".give-error");
          said.hidden = false;
          said.textContent = `Couldn't hand it over: ${err.message}`;
          ok.disabled = false;
        }
      };
    }, (err) => { overlay.querySelector("p").textContent = `Couldn't load your agents: ${err.message}`; });
  });
}
