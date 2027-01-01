import { loadError } from "/assets/supervision.js";
// sees.js — what an agent or connected app can see, kind by kind: its label, the one question about
// kinds it was never given, a switch for each, what it asked for and didn't get, and a look at what it
// would get now. Every word about a kind comes from the server (core store/sees.rs, the one table), so
// a card, the sign-in page and what a request gets always agree.
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) =>
  ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

const andList = (names) => names.length < 2 ? names.join("") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;

/// The switches: `kinds` as the server describes them, `at` the level each stands at. `scope` keeps
/// one card's ids apart from another's.
export function seesSwitches(kinds, at, scope) {
  return `<div class="sees-switches">${kinds.filter((k) => !k.by_clearance).map((k) => {
    const id = `sees-${esc(scope)}-${esc(k.id)}`;
    const now = at[k.id] || "off";
    return `<label class="sees-row" for="${id}"><span><b>${esc(k.name[0].toUpperCase() + k.name.slice(1))}</b>
      <small>${esc(k.what)}${k.why ? `. Shows nothing yet: ${esc(k.why)}` : ""}</small></span>
      <select id="${id}" data-sees="${esc(k.id)}" data-was="${esc(now)}">${k.levels.map((l) =>
        `<option value="${esc(l.id)}" ${l.id === now ? "selected" : ""}>${esc(l.label)}</option>`).join("")}</select></label>`;
  }).join("")}</div>`;
}

/// The switches under `host` the owner moved, and where to. The rest are left out: a kind never
/// decided stays undecided (the card asks), and an "off" is recorded only when they turn one off.
export const changedSees = (host) => Object.fromEntries([...host.querySelectorAll("[data-sees]")]
  .filter((s) => s.value !== s.dataset.was).map((s) => [s.dataset.sees, s.value]));

/// Is anything on by the switches under `host`, as they stand now (or `was`: as saved)?
export const anySees = (host, was = false) => [...host.querySelectorAll("[data-sees]")]
  .some((s) => (was ? s.dataset.was : s.value) !== "off");

/// Put the switches under `host` where a preset puts them.
export function setSees(host, levels) {
  host.querySelectorAll("[data-sees]").forEach((s) => {
    s.value = s.dataset.was = levels?.[s.dataset.sees] || "off";
  });
}

/// Asked before a save that leaves nothing on: it ends the key.
export const endsItsKey = (name) => ({
  title: `Leave ${name} nothing to see?`,
  body: "With no memories and nothing else turned on, its key stops working at once. To let it back in you give it a new one.",
  action: "end its access",
});

/// Everything about one agent or app. `what` names it ("connection" or "agent"); `label` false where
/// the page has said it already.
export function seesSection(sees, id, what = "connection", label = true, name = "") {
  if (!sees) return "";
  const ask = (sees.undecided || []).map((k) => k.name);
  const refused = sees.refused || [];
  const open = sees.through_its_key || [];
  const nameOf = (kind) => sees.kinds.find((k) => k.id === kind)?.name || kind;
  return `<div class="sees" data-sees-of="${esc(id)}" data-undecided="${esc((sees.undecided || []).map((k) => k.id).join(" "))}"
    data-name="${esc(name)}" data-memories="${sees.kinds.some((k) => k.by_clearance && k.level !== "off") ? "1" : ""}">
    ${label ? `<p class="sees-label"><b>Can see:</b> ${esc(sees.label)}</p>` : ""}
    ${ask.length ? `<div class="sees-ask" role="group" aria-label="What it can't see">
      <span>This ${what} can't see: ${esc(ask.join(", "))}.</span>
      <button class="btn sees-on">Turn on</button><button class="btn btn-quiet sees-off">Keep off</button></div>` : ""}
    ${open.length ? `<p class="meta">Its key still opens your ${esc(andList(open.map(nameOf)))} list. Keep it off to close that too.</p>` : ""}
    ${refused.length ? `<p class="meta">Asked for, but off: ${esc(refused.map((r) =>
      `${r.name} (${r.count === 1 ? "once" : `${r.count} times`}, last ${String(r.at).slice(0, 10)})`).join("; "))}.</p>` : ""}
    <details class="sees-more"><summary>Choose what it can see</summary>
      ${seesSwitches(sees.kinds, Object.fromEntries(sees.kinds.map((k) => [k.id, k.set])), id)}
      <button class="btn btn-quiet sees-save">Save</button></details>
    <details class="sees-preview"><summary>See what this ${what} sees</summary><div aria-live="polite"></div></details>
    <p class="meta sees-note" role="alert" hidden></p>
  </div>`;
}

const previewRow = (k) => `<div class="sees-kind"><b>${esc(k.name[0].toUpperCase() + k.name.slice(1))}</b>
  ${k.items.length ? `<ul>${k.items.map((i) => `<li>${esc(i.title)}${i.at ? ` <span class="meta">${esc(String(i.at).slice(0, 10))}</span>` : ""}</li>`).join("")}</ul>`
    : `<p class="meta">${k.level === "off" ? esc(k.note || "Off") : "Nothing there now"}</p>`}</div>`;

/// Wire every section under `host`. `changed(id)` runs after a save. `save(el, button)`, where the page
/// has more to save with the switches, takes the place of the section's own Save.
export function wireSees(host, { api, apiPost, confirmDanger, changed, save: together }) {
  host.querySelectorAll("[data-sees-of]").forEach((el) => {
    const id = el.dataset.seesOf;
    const said = el.querySelector(".sees-note");
    const fail = (err) => { said.hidden = false; said.textContent = err.message; };
    const save = async (button, levels) => {
      button.disabled = true;
      try {
        await apiPost("/v1/agents/sees", { id, sees: levels });
        await changed(id);
      } catch (err) { button.disabled = false; fail(err); }
    };
    // only the kinds never decided: the others stay as they are
    const asked = () => [...el.querySelectorAll("[data-sees]")].map((s) => s.dataset.sees)
      .filter((k) => (el.dataset.undecided || "").split(" ").includes(k));
    const on = el.querySelector(".sees-on");
    if (on) on.onclick = () => save(on, Object.fromEntries(asked().map((k) => [k, "on"])));
    const off = el.querySelector(".sees-off");
    if (off) off.onclick = () => save(off, Object.fromEntries(asked().map((k) => [k, "off"])));
    const button = el.querySelector(".sees-save");
    button.onclick = together ? () => together(el, button) : async () => {
      const moved = changedSees(el);
      if (!Object.keys(moved).length) { fail({ message: "Nothing changed." }); return; }
      if (!el.dataset.memories && anySees(el, true) && !anySees(el)
        && !(await confirmDanger(endsItsKey(el.dataset.name || "it")))) return;
      save(button, moved);
    };
    const look = el.querySelector(".sees-preview");
    look.ontoggle = async () => {
      if (!look.open) return;
      const into = look.querySelector("div");
      into.innerHTML = `<p class="meta">Looking…</p>`;
      try {
        const seen = (await api(`/v1/agents/sees/preview?id=${encodeURIComponent(id)}`)).preview;
        into.innerHTML = seen.refused ? `<p class="meta">Nothing now: ${esc(seen.refused)}</p>`
          : `<p class="meta">The newest of each. It can look up the rest.</p>${seen.kinds.map(previewRow).join("")}`;
      } catch { loadError(into, "access preview", () => look.ontoggle()); }
    };
  });
}
