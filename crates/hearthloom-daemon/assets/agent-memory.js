// agent-memory.js — what you told an agent, in your own words (the Memory tab on each agent's page;
// core store/guidance.rs, daemon agents/memory.rs). It is in front of every run and grants nothing. The
// server sends it only with the vault open, and its limits with it.
import { loadError } from "/assets/supervision.js";
import { vaultEpoch, watchVault } from "/assets/configuration.js";

const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) =>
  ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
// The words come as they were typed, or Edit would change them, so what can't be seen is marked here:
// the set of core unseen.rs.
const UNSEEN = new RegExp("[\\u{0}-\\u{8}\\u{E}-\\u{1F}\\u{7F}-\\u{84}\\u{86}-\\u{9F}\\u{AD}\\u{34F}\\u{61C}\\u{115F}\\u{1160}"
  + "\\u{17B4}\\u{17B5}\\u{180B}-\\u{180F}\\u{200B}-\\u{200F}\\u{202A}-\\u{202E}\\u{2060}-\\u{206F}\\u{2800}\\u{3164}"
  + "\\u{E000}-\\u{F8FF}\\u{FE00}-\\u{FE0F}\\u{FEFF}\\u{FFA0}\\u{FFF9}-\\u{FFFB}\\u{13430}-\\u{1343F}\\u{1BCA0}-\\u{1BCA3}"
  + "\\u{1D173}-\\u{1D17A}\\u{E0000}-\\u{E007F}\\u{E0100}-\\u{E01EF}\\u{F0000}-\\u{FFFFD}\\u{100000}-\\u{10FFFD}]", "gu");
const marked = (s) => esc(s).replace(UNSEEN, (c) =>
  `<mark class="unseen">⟦U+${c.codePointAt(0).toString(16).toUpperCase().padStart(4, "0")}⟧</mark>`);

/// Where something was said; here goes without saying, and a channel not named yet is shown by its id.
const SAID_IN = { slack: "Slack", telegram: "Telegram" };
/// From how many characters left they are counted.
const FEW = 100;

/// The day something was said: "1 January", with the year when it isn't this one.
function dayOf(at) {
  const day = new Date(at);
  if (Number.isNaN(day.getTime())) return "";
  const year = day.getFullYear() === new Date().getFullYear() ? {} : { year: "numeric" };
  return day.toLocaleDateString("en-GB", { day: "numeric", month: "long", ...year });
}

/// How much of it a run had in front of it (`told` of a job); nothing for a run that had none.
export function toldLine(told) {
  if (!told?.n) return "";
  const day = dayOf(told.newest);
  const from = !day ? "" : told.n === 1 ? `, from ${day}` : `, the newest from ${day}`;
  return `<p class="meta told-line">Had what you told it: ${Number(told.n)} thing${told.n === 1 ? "" : "s"}${esc(from)}.</p>`;
}

/// What is said of the length of what is typed: only when few are left, or it is too long.
export function leftOf(words, most) {
  const left = most - [...words.trim()].length;
  if (left > FEW) return "";
  return left < 0 ? `${-left} character${left === -1 ? "" : "s"} too many` : `${left} character${left === 1 ? "" : "s"} left`;
}

/// What it was told, the newest first. `editing` is the one in the box above.
export function memoryRows(told, editing = null) {
  if (!told.length) return `<p class="meta">Nothing yet. Tell it how you like things done, or what it should know.</p>`;
  return told.map((t) => {
    const name = esc([...t.words.replace(/\s+/g, " ")].slice(0, 40).join(""));
    return `<article class="memory-row" data-told="${esc(t.id)}">
      <p class="memory-words">${marked(t.words)}</p>
      <div class="memory-foot"><span class="meta"><time datetime="${esc(t.at)}">${esc(dayOf(t.at))}</time>${
        t.via ? ` · said in ${esc(Object.hasOwn(SAID_IN, t.via) ? SAID_IN[t.via] : t.via)}` : ""}</span>${
        t.id === editing ? `<span class="meta">You're changing this above</span>`
          : `<span class="memory-acts"><button class="linkish" data-do="edit" aria-label="Edit: ${name}">Edit</button>
        <button class="linkish" data-do="remove" aria-label="Remove: ${name}">Remove</button></span>`}</div></article>`;
  }).join("");
}

/// The tab: the box, then what it goes by now. `wireMemory` fills the box, so nothing typed is markup.
export function memoryBody(view) {
  const name = esc(view.agent.name);
  return `<label class="memory-tell"><span>Tell ${name} something to remember</span>
      <textarea class="memory-box" rows="3"></textarea></label>
    <p class="meta memory-left" hidden></p>
    <div class="memory-save"><button class="btn" data-do="save">Remember this</button>
      <button class="btn btn-quiet" data-do="cancel" hidden>Cancel</button></div>
    <p class="meta memory-said" role="status"></p>
    <p class="meta">It follows this from its next job on. If two things disagree, the newer one counts. This never changes what it may read or do.</p>
    ${view.host_keeps_it ? "" : `<p class="memory-old">${name}'s computer runs an older Hearthloom: it follows this once that is updated.</p>`}
    <h3>What you've told it</h3>
    <div class="memory-list"></div>`;
}

export const memorySection = (id) =>
  `<section class="memory-tab" data-memory-of="${esc(id)}"><p class="meta">Loading…</p></section>`;

/// What is typed and not kept yet, per agent, so that no repaint, failed save or look at another page
/// loses it: a new thing, and each change begun. Held only in this page, and gone with the vault.
const typed = new Map();
function typedFor(id) {
  const held = typed.get(id);
  if (held?.epoch === vaultEpoch()) return held;
  const fresh = { epoch: vaultEpoch(), words: "", editing: null, changes: new Map() };
  typed.set(id, fresh);
  return fresh;
}

export function wireMemory(body, { api, apiPost }) {
  body.querySelectorAll("[data-memory-of]").forEach((el) => {
    const agent = el.dataset.memoryOf;
    let draft = typedFor(agent);
    let view = null;
    let busy = false;
    const at = (selector) => el.querySelector(selector);
    const here = (epoch) => el.isConnected && epoch === vaultEpoch();

    watchVault(el, (status) => {
      if (status.locked) { typed.clear(); view = null; el.replaceChildren(); }
      else draft.epoch = vaultEpoch();
    });

    const count = () => {
      const left = at(".memory-left");
      left.textContent = leftOf(at(".memory-box").value, view.most.chars);
      left.hidden = !left.textContent;
      left.classList.toggle("is-failed", left.textContent.endsWith("too many"));
    };
    const draw = () => {
      const old = draft.editing && view.told.find((t) => t.id === draft.editing);
      if (draft.editing && !old) { // taken back somewhere else meanwhile: what was typed is a new thing
        draft.words = [draft.words, draft.changes.get(draft.editing)].filter((w) => w?.trim()).join("\n");
        draft.changes.delete(draft.editing);
        draft.editing = null;
      }
      at(".memory-box").value = old ? draft.changes.get(old.id) ?? old.words : draft.words;
      at('[data-do="save"]').textContent = old ? "Save change" : "Remember this";
      at('[data-do="cancel"]').hidden = !old;
      at(".memory-list").innerHTML = memoryRows(view.told, draft.editing);
      count();
    };
    const say = (text, { failed = false, undo = "" } = {}) => {
      const said = at(".memory-said");
      said.classList.toggle("is-failed", failed);
      said.innerHTML = `${esc(text)}${undo ? ` <button class="linkish" data-do="undo" data-id="${esc(undo)}">Undo</button>` : ""}`;
    };
    /// Send a change; `after` runs on its answer even when this page was left meanwhile.
    const send = async (path, payload, after, undo = "") => {
      if (busy) return;
      busy = true;
      const epoch = vaultEpoch();
      at(".memory-box").readOnly = true;
      try {
        const answer = await apiPost(path, payload);
        const said = after(answer);
        if (here(epoch)) { view = answer; draw(); say(...said); }
      } catch (err) {
        if (here(epoch)) { draw(); say(err.message.replace(/^./, (c) => c.toUpperCase()), { failed: true, undo }); }
      }
      busy = false;
      if (here(epoch)) at(".memory-box").readOnly = false;
    };
    const save = async () => {
      const words = at(".memory-box").value;
      const replaces = draft.editing;
      if (!words.trim()) { say("Write what it should remember first."); at(".memory-box").focus(); return; }
      const held = () => replaces ? draft.changes.get(replaces) : draft.words;
      const sent = held();
      const done = () => {
        if (held() !== sent) return; // typed since, in this tab opened again: that stays
        if (!replaces) { draft.words = ""; return; }
        draft.changes.delete(replaces);
        if (draft.editing === replaces) draft.editing = null;
      };
      if (replaces && words.trim() === view.told.find((t) => t.id === replaces)?.words) { done(); draw(); say("Nothing changed."); return; }
      await send("/v1/agents/guidance", { id: agent, words, ...(replaces ? { replaces } : {}) }, (answer) => {
        done();
        return [answer.known ? "It knows that already." : replaces ? "Changed." : "It will remember that."];
      });
    };
    const remove = async (row) => {
      if (busy) return;
      const id = row.dataset.told;
      row.hidden = true;
      await send("/v1/agents/guidance/remove", { id }, () => ["Removed.", { undo: id }]);
      at('[data-do="undo"]')?.focus();
    };

    el.oninput = (event) => {
      if (!view || !event.target.matches(".memory-box")) return;
      if (draft.editing) draft.changes.set(draft.editing, event.target.value);
      else draft.words = event.target.value;
      count();
    };
    el.onclick = (event) => {
      const button = event.target.closest("[data-do]");
      if (!button || !view || busy) return;
      const row = button.closest("[data-told]");
      const act = button.dataset.do;
      if (act === "save") return save();
      if (act === "remove") return remove(row);
      if (act === "undo") return send("/v1/agents/guidance/restore", { id: button.dataset.id }, () => ["Put back."], button.dataset.id);
      if (act === "cancel") draft.changes.delete(draft.editing);
      draft.editing = act === "edit" ? row.dataset.told : null;
      draw();
      say("");
      at(".memory-box").focus({ preventScroll: true });
      at(".memory-tell").scrollIntoView({ block: "nearest" }); // with its label, which says whose it is
    };

    const load = async () => {
      const epoch = vaultEpoch();
      try {
        const answer = await api(`/v1/agents/guidance?id=${encodeURIComponent(agent)}`);
        if (!here(epoch)) return;
        view = answer;
        el.innerHTML = memoryBody(view);
        draw();
      } catch { if (here(epoch)) loadError(el, "what you've told it", load); }
    };
    return load();
  });
}
