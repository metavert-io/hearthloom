import { watchVault, region, escape as esc } from "/assets/configuration.js";

export async function mount(view, { api, apiPost, apiDelete, paintVault, refreshChips, bodyCache, wireExportCard, noteTitle }) {
  let vaultLocked = true;
  view.innerHTML = `
    <span class="eyebrow">privacy</span>
    <h1 class="pagehead">The vault</h1>
    <p class="subhead">The locked vault hides private material from every view and read. Unlocking it lasts 15 minutes.</p>
    <div class="digest" id="vault-card"><div class="meta">checking the lock…</div></div>
    <h2 class="section-title" style="margin-top:var(--s6)">Full export</h2>
    <div class="card" id="export-card">
      <p class="meta">Download a backup that can rebuild your whole record. <b>Requires the vault unlocked: it includes private material.</b></p>
      <details><summary>What's in the export</summary><p>The zip includes the database snapshot, original memories, notes, media and readable JSON tables. Its manifest lists exclusions and their reasons.</p></details>
      <div class="tend-actions">
        <button class="btn" id="export-start">Prepare my export</button>
        <a class="btn" id="export-download" href="/v1/export/download" download hidden>⬇ download export</a>
      </div>
      <div id="export-progress" class="meta" style="margin-top:var(--s2)" hidden></div>
    </div>
    <h2 class="section-title" style="margin-top:var(--s6)">Vaulted notes</h2>
    <p class="meta" style="color:var(--ink-mute);max-width:60ch">Vault a single note with the
      <b>🔒 button in its editor</b>. Unlock the vault to see its contents.</p>
    <div id="vaulted-notes"><div class="meta">counting…</div></div>
    <h2 class="section-title" style="margin-top:var(--s6)">Notes by origin</h2>
    <p class="meta" style="color:var(--ink-mute);max-width:60ch">Vault a whole source, such as notes imported from Notion, including its saved snapshots. Unvaulting keeps anything matched by a privacy rule private.</p>
    <div id="note-origins"><div class="meta">counting…</div></div>
    <h2 class="section-title" style="margin-top:var(--s6)">Privacy rules</h2>
    <p class="meta" style="color:var(--ink-mute);max-width:60ch">Rules mark matching material
      private — retroactively when added, and automatically at ingest forever after.
      Content is never altered; only the scope label moves.</p>
    <div class="searchbar" style="margin-top:var(--s4)">
      <select aria-label="Rule kind" id="rule-kind" class="btn">
        <option value="domain">domain</option>
        <option value="term">search term</option>
        <option value="entity">entity</option>
        <option value="place">place</option>
      </select>
      <input aria-label="Private matching text" id="rule-pattern" placeholder="e.g. privateclinic.example">
      <button class="btn" id="rule-add">Add rule</button>
    </div>
    <div id="rule-log" class="meta" style="color:var(--accent)"></div>
    <div id="rule-list"></div>`;
  wireExportCard();

  const paintVaultCard = (status) => {
    if (!view.isConnected) return;
    vaultLocked = status.locked;
    paintVault(status);
    view.querySelector("#vault-card").innerHTML = status.locked
      ? `<h2>🔒 Locked</h2>
         <p class="meta">Private material is invisible on every surface. Unlock to see it
         here and everywhere else for 15 minutes.</p>
         <div class="tend-actions"><button class="btn" id="vault-act" data-act="unlock">Unlock for 15 minutes</button></div>`
      : `<h2>🔓 Open</h2>
         <p class="meta">Private material is visible. Relocks itself in
         ~${Math.max(1, Math.round(status.seconds_remaining / 60))} minute(s).</p>
         <div class="tend-actions"><button class="btn" id="vault-act" data-act="lock">Lock now</button></div>`;
    view.querySelector("#vault-act").onclick = async (event) => {
      const status = await apiPost("/v1/vault", {
        actor: "human:dashboard",
        action: event.target.dataset.act,
      });
      bodyCache.clear();
      refreshChips();
      paintVault(status); // masthead lock + the Ask history follow at once
      paintVaultCard(status);
      // the gated sections reveal/hide with the lock
      paintVaultedNotes();
      paintRules();
      paintNoteOrigins();
    };
  };

  // — note origins: vault/unvault whole imports in one gesture —
  const paintNoteOrigins = () => region(view.querySelector("#note-origins"), "note origins", async () => {
    const host = view.querySelector("#note-origins");
    if (!host || !view.isConnected) return;
    if (vaultLocked) { host.innerHTML = "<p>Unlock the vault to review origins and their privacy.</p>"; return; }
    const { origins } = await api("/v1/notes/origins");
    if (!view.isConnected || vaultLocked) return;
    host.innerHTML = (origins || []).map((o) => `
      <div class="card tend-card">
        <div class="tend-pair">
          <span class="typebadge">${esc(o.origin)}</span>
          <b>${o.total} note${o.total === 1 ? "" : "s"}</b>
          <span class="meta">${o.private ? `${o.private} in the vault` : "none vaulted"}</span>
          <span style="margin-left:auto; display:flex; gap:6px">
            ${o.private < o.total ? `<button class="btn" data-vault="${esc(o.origin)}">🔒 vault all</button>` : ""}
            ${o.private > 0 ? `<button class="btn btn-quiet" data-unvault="${esc(o.origin)}">unvault</button>` : ""}
          </span>
        </div>
      </div>`).join("") || `<p class="meta" style="color:var(--ink-mute)">no notes yet.</p>`;
    host.querySelectorAll("[data-vault]").forEach((b) => {
      b.onclick = async () => {
        b.disabled = true;
        const r = await apiPost("/v1/notes/scope",
          { actor: "human:dashboard", origin: b.dataset.vault, scope: "private" });
        toastLine(`${r.notes} ${b.dataset.vault} notes moved into the vault`);
        paintNoteOrigins();
      };
    });
    host.querySelectorAll("[data-unvault]").forEach((b) => {
      b.onclick = async () => {
        b.disabled = true;
        const r = await apiPost("/v1/notes/scope",
          { actor: "human:dashboard", origin: b.dataset.unvault, scope: "personal" });
        toastLine(`${r.notes} ${b.dataset.unvault} notes re-scoped (rule matches stay private)`);
        paintNoteOrigins();
      };
    });
  });
  const toastLine = (msg) => {
    const el = view.querySelector("#rule-log");
    if (el) el.textContent = msg;
  };

  const paintRules = () => region(view.querySelector("#rule-list"), "privacy rules", async () => {
    const { rules, locked } = await api("/v1/privacy/rules");
    if (!view.isConnected) return;
    if (locked || vaultLocked) { view.querySelector("#rule-list").innerHTML = "<p>Unlock the vault to see privacy rules.</p>"; return; }
    view.querySelector("#rule-list").innerHTML = rules.length
      ? rules.map((rule) => `
        <div class="card tend-card">
          <div class="tend-pair">
            <span class="typebadge">${esc(rule.kind)}</span>
            ${rule.pattern === null
              ? `<b class="mono" style="color:var(--ink-mute)">🔒 unlock to reveal</b>`
              : `<b class="mono">${esc(rule.pattern)}</b>`}
            <span class="meta" style="color:var(--ink-mute)">since ${esc(rule.created_at.slice(0, 10))}</span>
            ${rule.pattern === null ? "" : `<button class="btn" style="margin-left:auto" data-rm="${esc(rule.id)}">remove</button>`}
          </div>
        </div>`).join("")
      : `<p class="meta" style="color:var(--ink-mute);margin-top:var(--s4)">no rules yet.</p>`;
    view.querySelectorAll("[data-rm]").forEach((button) => {
      button.onclick = async () => {
        await apiDelete(`/v1/privacy/rules/${button.dataset.rm}?actor=human:dashboard`);
        view.querySelector("#rule-log").textContent =
          "rule removed — already-private episodes stay private (correct them in Browse)";
        paintRules();
      };
    });
  });

  const paintVaultedNotes = () => region(view.querySelector("#vaulted-notes"), "vaulted notes", async () => {
    const host = view.querySelector("#vaulted-notes");
    if (!host) return;
    const { count, notes, locked } = await api("/v1/notes/vaulted");
    if (!view.isConnected) return;
    if (locked || vaultLocked) { host.innerHTML = "<p>Unlock the vault to see vaulted notes.</p>"; return; }
    if (!count) { host.innerHTML = "<p>No notes in the vault.</p>"; return; }
    host.innerHTML = notes.map((n) => `
      <div class="note-row" data-note="${esc(n.id)}">
        <span class="note-title">${noteTitle(n.title)}</span>
        <span class="meta">🔒 ${n.updated_at ? esc(n.updated_at.slice(0, 10)) : "—"}
          <button class="btn btn-quiet vn-unvault" data-note="${esc(n.id)}" data-v="${n.version}" title="take out of the vault">unvault</button></span>
      </div>`).join("");
    host.querySelectorAll(".note-row").forEach((row) => {
      row.onclick = (e) => { if (!e.target.closest("button")) window.__openNoteById?.(row.dataset.note); };
    });
    host.querySelectorAll(".vn-unvault").forEach((btn) => {
      btn.onclick = async () => {
        await apiPost(`/v1/notes/${btn.dataset.note}`, { actor: "human:dashboard", scope: "personal", version: +btn.dataset.v });
        paintVaultedNotes();
      };
    });
  });

  watchVault(view.querySelector("#vault-card"), (status) => {
    vaultLocked = status.locked;
    for (const selector of ["#vaulted-notes", "#note-origins", "#rule-list", "#rule-log", "#export-progress"]) view.querySelector(selector).replaceChildren();
    view.querySelector("#export-download").hidden = true;
    paintVaultCard(status);
    paintVaultedNotes(); paintRules(); paintNoteOrigins();
  });
  await region(view.querySelector("#vault-card"), "vault status", async () => {
    paintVaultCard(await api("/v1/vault"));
    await Promise.all([paintNoteOrigins(), paintRules(), paintVaultedNotes()]);
  });

  view.querySelector("#rule-add").onclick = async () => {
    const pattern = view.querySelector("#rule-pattern").value.trim();
    if (!pattern) return;
    const log = view.querySelector("#rule-log");
    try {
      const result = await apiPost("/v1/privacy/rules", {
        actor: "human:dashboard",
        kind: view.querySelector("#rule-kind").value,
        pattern,
      });
      log.textContent = `rule added — ${result.episodes_relabeled} existing episode(s) moved to the vault`;
      view.querySelector("#rule-pattern").value = "";
      refreshChips();
      paintRules();
    } catch (err) {
      log.textContent = err.message;
    }
  };
}

