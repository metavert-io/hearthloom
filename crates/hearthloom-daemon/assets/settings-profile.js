import { escape as esc, watchVault, region } from "/assets/configuration.js";

export async function mount(view, { api, apiPost }) {
  view.innerHTML = `    <div class="card">
      <div id="set-profile-card"><div class="loading">…</div></div>
      <div id="set-id-current" class="meta" style="margin:var(--s2) 0"></div>
      <p class="meta">Your name and emails are how commits, invites, mail and messages
        all resolve to <b>one person — you</b>. Claiming an email below writes it into
        the record (a work email labels its material <i>work</i>); the card above is
        your face to connected friends. All identities live under
        <a href="#/browse">Memories → identities</a>.</p>
      <div class="searchbar" style="flex-wrap:wrap">
        <input aria-label="Your name" id="set-id-name" placeholder="your name" style="flex:1">
        <input aria-label="Your email" id="set-id-email" placeholder="an email of yours" style="flex:1">
        <select aria-label="Life area" id="set-id-scope">
          <option value="personal">personal</option><option value="work">work</option>
          <option value="family">family</option><option value="health">health</option>
        </select>
        <button class="btn" id="set-id-claim">claim it as mine</button>
      </div>
      <p class="meta" id="set-id-note" hidden></p>
    </div>
`;
  await window.mountProfileCard?.(view.querySelector("#set-profile-card"));
  const paintIdentities = async () => {
    const el = view.querySelector("#set-id-current");
    // YOUR identities only — the attributes on your own Person entity
    // (the identities table holds every entity's handles, not just yours)
    const card = await api("/v1/network/mycard");
    if (!card.name) { el.textContent = "save your name above, then claim an email below."; return; }
    const dossier = await api(`/v1/entity/${encodeURIComponent(card.name)}`).catch((err) => {
      if (err.status === 404) return null;
      throw err;
    });
    const attrs = (dossier?.attributes || []).filter(([k]) => k === "email" || k === "handle" || k === "phone");
    el.innerHTML = attrs.length
      ? `claimed as ${esc(card.name)}: ` + attrs.map(([k, v]) =>
          `<span class="task-tag plain-tag">${esc(k)}: ${esc(v)}
            <button class="linkish set-id-rm" data-kind="${esc(k)}" data-value="${esc(v)}"
              title="remove this claim (mis-claimed by accident?)">×</button></span>`).join(" ")
      : `no identities claimed for ${esc(card.name)} yet — claim one below.`;
    el.querySelectorAll(".set-id-rm").forEach((btn) => {
      btn.onclick = async () => {
        try { await apiPost("/v1/identity/unclaim", {
          actor: "human:dashboard", kind: btn.dataset.kind, value: btn.dataset.value,
        });
        await paintIdentities(); }
        catch { const note = view.querySelector("#set-id-note"); note.hidden = false; note.textContent = "Couldn’t remove this identity. Try again."; }
      };
    });
  };
  watchVault(view.querySelector("#set-id-current"), () => {
    view.querySelector("#set-id-current").replaceChildren();
    region(view.querySelector("#set-id-current"), "identities", paintIdentities);
  });
  await region(view.querySelector("#set-id-current"), "identities", paintIdentities);
  view.querySelector("#set-id-claim").onclick = async () => {
    const note = view.querySelector("#set-id-note");
    const name = view.querySelector("#set-id-name").value.trim();
    const email = view.querySelector("#set-id-email").value.trim();
    note.hidden = false;
    if (!name || !email.includes("@")) {
      note.textContent = "✗ both a name and an email are needed";
      return;
    }
    try {
      await apiPost("/v1/identity/claim", {
        actor: "human:dashboard", entity: name, kind: "email",
        value: email, scope: view.querySelector("#set-id-scope").value,
      });
      note.textContent = `✓ ${email} is yours — future imports through it resolve to ${name}`;
      view.querySelector("#set-id-email").value = "";
      await region(view.querySelector("#set-id-current"), "identities", paintIdentities);
    } catch (err) {
      note.textContent = `✗ ${err.message}`;
    }
  };

}
