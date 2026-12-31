const dialogs = [];

export function containDialog(host, close, label) {
  const previous = document.activeElement;
  const entry = { host };
  dialogs.push(entry);
  host.setAttribute("role", "dialog");
  host.setAttribute("aria-modal", "true");
  host.setAttribute("aria-label", label);
  host.tabIndex = -1;
  const controls = () => [...host.querySelectorAll('button, a[href], input, select, textarea, [tabindex="0"]')]
    .filter((el) => !el.disabled && !el.closest("[hidden]") && el.getClientRects().length);
  const focus = () => (controls()[0] || host).focus();
  // Escape reaches the field first: a list open there, or an inner editor, closes before the dialog.
  const escape = (e) => {
    if (e.key !== "Escape" || e.defaultPrevented || dialogs.at(-1) !== entry) return;
    e.preventDefault(); e.stopImmediatePropagation(); close();
  };
  const onKey = (e) => {
    if (dialogs.at(-1) !== entry) return;
    if (e.key === "Escape" && !host.contains(e.target)) escape(e);
    if (e.key !== "Tab") return;
    const list = controls();
    const index = list.indexOf(document.activeElement);
    if (!list.length || index < 0 || e.shiftKey && index === 0 || !e.shiftKey && index === list.length - 1) {
      e.preventDefault();
      (e.shiftKey ? list.at(-1) || host : list[0] || host).focus();
    }
  };
  const onFocus = (e) => {
    if (dialogs.at(-1) === entry && !host.contains(e.target)) focus();
  };
  let released = false;
  const release = () => {
    if (released) return;
    released = true;
    observer.disconnect();
    document.removeEventListener("keydown", onKey, true);
    host.removeEventListener("keydown", escape);
    document.removeEventListener("focusin", onFocus);
    const index = dialogs.indexOf(entry);
    if (index >= 0) dialogs.splice(index, 1);
    if (previous?.isConnected && previous !== document.body && !previous.closest("[hidden]")) previous.focus();
    else {
      const target = dialogs.at(-1)?.host || document.querySelector("#view h1");
      if (target) { target.tabIndex = -1; target.focus(); }
    }
  };
  const observer = new MutationObserver(() => { if (!host.isConnected || host.hidden) release(); });
  observer.observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ["hidden"] });
  document.addEventListener("keydown", onKey, true);
  host.addEventListener("keydown", escape);
  document.addEventListener("focusin", onFocus);
  queueMicrotask(() => { if (!released && !host.contains(document.activeElement)) focus(); });
  return release;
}
