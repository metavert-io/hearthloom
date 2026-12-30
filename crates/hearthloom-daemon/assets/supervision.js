const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) =>
  ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

export const preview = (s, max = 120) => {
  const text = String(s || "").replace(/\s+/g, " ").trim();
  return text.length > max ? `${text.slice(0, max)}…` : text;
};

export function loadError(host, name, retry) {
  host.hidden = false;
  host.innerHTML = `<p class="load-error" role="status">Couldn't load ${esc(name)}.
    <button class="btn btn-quiet load-retry">Retry</button></p>`;
  host.querySelector(".load-retry").onclick = retry;
}

export function ownerChecks(tasks) {
  return (tasks || []).flatMap((t) => t.status !== "done" ? [] :
    (t.checks?.checks || []).filter((c) => c.check.kind === "owner" && !c.answered)
      .map((c) => ({ kind: "check", id: `${t.id}/${c.index}`, agent: t.agent,
        summary: c.check.question, link: "#/agents/decisions" })));
}

export function decisionItems(digest, checks) {
  return [...(digest.needs_you || []), ...ownerChecks(checks)];
}

export function decisionLine(i) {
  if (i.kind === "approval") return `${i.agent}: ${i.what} — ${i.summary}`;
  if (i.kind === "check") return `${i.agent}: ${i.summary}`;
  if (i.kind === "held_entry") return `${i.writer}: allow an entry on ${i.board}`;
  if (i.kind === "proposal") return `${i.writer}: answer a proposed post on ${i.board}`;
  return `${i.from} → ${i.to}: allow a message`;
}

export function decisions(digest, checks, limit = 3) {
  const items = decisionItems(digest, checks);
  const total = Number(digest.counts?.needs_you || 0) + ownerChecks(checks).length;
  const shown = items.slice(0, limit);
  if (!total) return `<p class="meta">Nothing is waiting for you.</p>`;
  return `<h2 class="section-title">Needs your decision</h2>
    <ul class="summary-list">${shown.map((i) => `<li><a href="${esc(i.kind === "held_entry" || i.kind === "proposal"
      ? i.link : "#/agents/decisions")}">${esc(preview(decisionLine(i), 150))}</a></li>`).join("")}</ul>
    <a class="section-link" href="#/agents/decisions">${total > shown.length
      ? `${total - shown.length} more · ` : ""}All decisions</a>`;
}

export function changed(digest, limit = 2) {
  const items = (digest.moved || []).slice(0, limit);
  return `<h2 class="section-title">Since you last looked</h2>
    <ul class="summary-list">${items.map((i) => `<li><a href="${esc(i.link?.startsWith("#/agents")
      ? "#/agents/runs" : i.link || "#/agents/runs")}">${esc(preview(i.kind === "thread"
        ? `Thread settled: ${i.summary?.title || (i.between || []).join(" and ")}`
        : `${i.agent} ${i.status === "failed" ? "couldn't finish" : "finished"}: ${i.report?.title || i.request}`, 150))}</a></li>`).join("")}</ul>
    ${items.length ? "" : `<p class="meta">No new results.</p>`}
    <a class="section-link" href="#/desk/updates">All updates${digest.counts?.moved > items.length
      ? ` · ${digest.counts.moved - items.length} more` : ""}</a>`;
}
