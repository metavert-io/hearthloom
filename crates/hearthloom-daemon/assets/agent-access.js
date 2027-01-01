import { escape as esc } from "/assets/configuration.js";

const names = { read: "Look things up", write_record: "Add tasks & notes", communicate: "Email & messages", schedule: "Calendar", spend: "Money", files: "Files & commands", web: "Websites", friends: "Friends' Hearthlooms", other: "Other actions" };
export const effectiveRules = (entry, policy) => ({ ...policy, ...entry?.overrides,
  modes: { ...policy?.modes, ...entry?.overrides?.modes } });

export function actionSummary(entry, policy, mode) {
  const effective = effectiveRules(entry, policy);
  const classes = Object.keys(names).filter((cls) => (effective.modes[cls] || "ask") === mode);
  const own = classes.filter((cls) => entry?.overrides?.modes?.[cls]);
  const inherited = classes.filter((cls) => !entry?.overrides?.modes?.[cls]);
  const list = (items) => items.map((cls) => names[cls]).join(", ");
  return [list(own), inherited.length ? `${list(inherited)}${entry ? " (all-agent rules)" : ""}` : ""].filter(Boolean).join("; ") || "Nothing";
}

export function accessSummary(entry, policy, agents, node) {
  const c = entry.clearance || {};
  const p = effectiveRules(entry, policy);
  const talk = (c.talk || []).map((id) => id === "owner" ? "you" : agents.find((a) => a.id === id)?.name || id);
  const v = entry.envelope, e = v?.envelope || {};
  const from = (key) => entry.overrides?.[key] == null ? " (all-agent rules)" : "";
  return `<section class="access-summary" aria-label="Current access">
    ${entry.stopped ? `<p><b>Stopped. New work and key access are blocked.</b>${entry.stopped.reach ? ` ${esc(entry.stopped.reach)}` : ""}</p>` : ""}
    <p><b>Reads:</b> ${esc(c.sees?.label || c.says || "No record access chosen")}. Vault: never.</p>
    <p><b>May write to:</b> ${esc(talk.join(", ") || "No one")}${c.boards?.length ? `; boards: ${esc(c.boards.join(", "))}` : ""}.</p>
    <p><b>Without asking:</b> ${esc(actionSummary(entry, policy, "auto"))}.</p>
    <p><b>Asks about:</b> ${esc(actionSummary(entry, policy, "ask"))}. ${p.taint_guard ? `After reading outside text, always asks${from("taint_guard")}.` : `Outside-text safeguard is off${from("taint_guard")}.`}</p>
    <p><b>Works:</b> ${esc(node || "this node")}${v?.workdir ? ` · ${esc(v.workdir)}` : ""}. ${v ? `${e.network === "open" ? "Unrestricted network" : e.network === "none" ? "No network allowed" : "Selected network hosts"}; ${v.enforcement?.sandbox ? "sandbox enforced" : "sandbox not enforced"}${e.network !== "open" && !v.enforcement?.network ? "; network restriction not enforced for commands" : ""}.` : "Runtime is controlled by the external harness."}</p>
    <p><b>Limit:</b> ${esc(p.tasks_per_day)} tasks/day across agents${from("tasks_per_day")}; ${esc(p.actions_per_task)} actions/task${from("actions_per_task")}.</p>
    ${entry.depth && entry.depth !== "full" ? `<p><b>${entry.depth === "dispatch-only" ? "After dispatch, the agent's own settings apply." : "Only dispatch and flagged dangerous commands are checked."}</b></p>` : ""}
    ${!entry.agent.enabled || entry.moving ? `<p><b>${entry.moving ? "Moving: no work starts here." : "Turned off: no new tasks start."}</b></p>` : ""}
  </section>`;
}

export function retainGroups(host) {
  return [...host.querySelectorAll("[data-group]")].map((el) => ({ key: el.dataset.group, open: el.open,
    node: el.querySelector(".config-dirty")?.hidden === false ? el : null }));
}

export function restoreGroups(host, kept) {
  for (const item of kept) {
    const fresh = [...host.querySelectorAll("[data-group]")].find((el) => el.dataset.group === item.key);
    if (!fresh) continue;
    if (item.node) {
      const current = fresh.querySelector(".config-value");
      const kept = item.node.querySelector(".config-value");
      if (current && kept) kept.textContent = current.textContent;
      fresh.replaceWith(item.node);
    }
    (item.node || fresh).open = item.open;
  }
}
