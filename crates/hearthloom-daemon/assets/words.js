// words.js: words other programs and people wrote (what an agent was asked, what it reported, a line of
// its log), drawn so they can be read and their web addresses opened.
//
//   linked(text)   the text as it is, its web addresses as links
//   report(text)   a report: headings, lists, tables, code, bold and links drawn
//   plain(text)    the first words of a report, without its marks, for a row
//   host(address)  the site an address points at, "" for anything that isn't on the web
//
// All of it goes from the raw text to HTML once, piece by piece. Nothing is looked for in HTML already
// made, so no character of theirs can become a tag or an attribute. An address is a link only when it is
// http(s) and holds no name or password; no picture is loaded; where a link goes is always in view.
// It imports nothing, so tests/words/run.mjs runs it in Node.

export const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) =>
  ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

// What can't be seen: the set of core unseen.rs. Change both.
const UNSEEN = "[\\u{0}-\\u{8}\\u{E}-\\u{1F}\\u{7F}-\\u{84}\\u{86}-\\u{9F}\\u{AD}\\u{34F}\\u{61C}\\u{115F}\\u{1160}"
  + "\\u{17B4}\\u{17B5}\\u{180B}-\\u{180F}\\u{200B}-\\u{200F}\\u{202A}-\\u{202E}\\u{2060}-\\u{206F}\\u{2800}\\u{3164}"
  + "\\u{E000}-\\u{F8FF}\\u{FE00}-\\u{FE0F}\\u{FEFF}\\u{FFA0}\\u{FFF9}-\\u{FFFB}\\u{13430}-\\u{1343F}\\u{1BCA0}-\\u{1BCA3}"
  + "\\u{1D173}-\\u{1D17A}\\u{E0000}-\\u{E007F}\\u{E0100}-\\u{E01EF}\\u{F0000}-\\u{FFFFD}\\u{100000}-\\u{10FFFD}]";
// Where writing needs one: inside an emoji or a flag, and between two letters of a script that joins them.
const JOINED = "[\\p{Script=Arabic}\\p{Script=Devanagari}\\p{Script=Bengali}\\p{Script=Gujarati}\\p{Script=Gurmukhi}"
  + "\\p{Script=Kannada}\\p{Script=Malayalam}\\p{Script=Oriya}\\p{Script=Sinhala}\\p{Script=Tamil}\\p{Script=Telugu}]";
const NEEDED = "\\u{1F3F4}[\\u{E0030}-\\u{E0039}\\u{E0061}-\\u{E007A}]{2,7}\\u{E007F}"
  + "|\\p{Emoji}[\\u{FE0E}\\u{FE0F}]?(?:\\u{200D}\\p{Emoji}[\\u{FE0E}\\u{FE0F}]?)*"
  + `|${JOINED}[\\u{200C}\\u{200D}](?=${JOINED})`;
const SPECIAL = new RegExp(`(${NEEDED})|(⟦U\\+[0-9A-F]{4,6}⟧)|${UNSEEN}`, "gu");
const ONE_UNSEEN = new RegExp(UNSEEN, "u");

/// Text as HTML, each character that can't be seen shown as a mark, ⟦U+202E⟧, as the server writes it
/// where a person decides.
export const marked = (s) => esc(s).replace(SPECIAL, (c, needed, shown) => needed
  ?? `<mark class="unseen">${shown ?? `⟦U+${c.codePointAt(0).toString(16).toUpperCase().padStart(4, "0")}⟧`}</mark>`);

/* ————— addresses ————— */

// What no address in running text holds: space, quotes and brackets of a sentence, our own marks.
const STOP = "\\s<>\"`⟦⟧“”„«»。，、！？：；「」『』（）《》【】";
const FULL = new RegExp(`https?://[^${STOP}]+`, "iuy");
const BARE = new RegExp(`(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\\.)+([a-z]{2,18})(?::\\d{2,5})?(/[^${STOP}]*)?`, "iuy");
// An address without https:// is one when a path follows it, or when its ending is hardly ever
// anything else (readme.md and main.rs are files).
const ENDINGS = new Set(["com", "org", "net", "edu", "gov", "io", "ai", "dev", "app", "info", "blog", "site"]);

function web(address) {
  try {
    const url = new URL(address);
    const ok = /^https?:$/.test(url.protocol) && url.hostname && !url.username && !url.password;
    return ok ? url : null;
  } catch {
    return null;
  }
}

const many = (text, c) => text.split(c).length - 1;

/// An address without what belongs to the sentence around it: its full stop, the bracket it stands in.
function bounded(address) {
  const unseen = address.search(ONE_UNSEEN);
  let text = unseen < 0 ? address : address.slice(0, unseen);
  while (text) {
    const last = text.at(-1);
    const open = { ")": "(", "]": "[", "}": "{" }[last];
    const extra = open ? many(text, open) < many(text, last) : ".,;:!?'’*_~|\\…".includes(last);
    if (!extra) break;
    text = text.slice(0, -1);
  }
  return text;
}

/// The text was cut in this address: what is left of it would lead somewhere else.
const isCut = (text, end) => text[end] === "…" && end === text.length - 1;

/// The address that begins right here, as {text, url}, or null.
function addressAt(text, at) {
  const before = at > 0 ? text[at - 1] : "";
  if (/[\p{L}\p{N}]/u.test(before)) return null;
  FULL.lastIndex = at;
  let found = FULL.exec(text);
  if (found) {
    const address = bounded(found[0]);
    const url = !isCut(text, at + address.length) && web(address);
    return url ? { text: address, url } : null;
  }
  if (/[@./\\:_-]/.test(before)) return null; // the end of a mail address or a path
  BARE.lastIndex = at;
  found = BARE.exec(text);
  if (!found) return null;
  const address = bounded(found[0]);
  const path = address.includes("/") && !address.endsWith("/") || found[2] === "/";
  const ending = found[1].toLowerCase();
  const after = text[at + found[0].length] ?? "";
  if (!path && !ENDINGS.has(ending) || after === "@" || !address.includes(".")
      || isCut(text, at + address.length)) return null;
  const url = web(`https://${address}`);
  return url && { text: address, url };
}

export const host = (address) => web(String(address ?? ""))?.host.replace(/^www\./, "") ?? "";

/// A link that opens beside the page. Where it goes is said behind it unless its words say so themselves.
function link(url, html, said) {
  const site = url.host.replace(/^www\./, "");
  const bare = (s) => s.trim().replace(/^https?:\/\//i, "").replace(/^www\./i, "").replace(/\/$/, "").toLowerCase();
  const words = bare(said);
  const own = words === site || words === bare(url.href) || words.startsWith(`${site}/`);
  return `<a class="web-link" href="${esc(url.href)}" target="_blank" rel="noopener noreferrer nofollow">${html}</a>`
    + (own ? "" : ` <span class="meta">(${marked(site)})</span>`);
}

/* ————— one line of text ————— */

/// Where the bracket that opens here closes, or -1.
function closes(text, at, open, close) {
  let depth = 0;
  for (let i = at; i < text.length && i < at + 2100; i++) {
    if (text[i] === "\\") i++;
    else if (text[i] === open) depth++;
    else if (text[i] === close && --depth === 0) return i;
    else if (text[i] === "\n" && open === "(") return -1;
  }
  return -1;
}

/// A mark's end: the same mark again, with a word right before it, and for one that words hold too
/// (snake_case, 2 * 3) no word right after.
function ends(text, from, mark) {
  for (let at = text.indexOf(mark, from + 1); at >= 0; at = text.indexOf(mark, at + 1)) {
    if (/[\s\\]/.test(text[at - 1])) continue;
    if (mark.length === 2) return at;
    if (text[at + 1] === mark || text[at - 1] === mark) continue;
    if (!/[\p{L}\p{N}]/u.test(text[at + 1] ?? "")) return at;
  }
  return -1;
}

const DEEPEST = 6;

/// `how`: {marks: draw Markdown's marks, tags: false for words alone, links: false inside a link,
/// own(text, at): {html, length} for what only the owner's own notes may hold}.
function flow(text, how, depth = 0) {
  let out = "", held = "", at = 0;
  const open = new Set(); // marks with no end from here on: looked for once, not at each of them
  const endOf = (mark, find) => {
    const end = open.has(mark) ? -1 : find();
    if (end < 0) open.add(mark);
    return end;
  };
  const flush = () => { out += marked(held); held = ""; };
  const put = (html, length) => { flush(); out += html; at += length; };
  const wrap = (tag, html) => (how.tags === false ? html : `<${tag}>${html}</${tag}>`);
  const deeper = (inner, more) => flow(inner, { ...how, ...more }, depth + 1);
  while (at < text.length) {
    const c = text[at];
    const own = how.own?.(text, at);
    if (own) { put(own.html, own.length); continue; }
    if (how.marks && depth < DEEPEST) {
      if (c === "\\" && /[\\`*_[\](){}#+.!|>~-]/.test(text[at + 1] ?? "")) {
        held += text[at + 1];
        at += 2;
        continue;
      }
      if (c === "`") {
        const ticks = /^`+/.exec(text.slice(at, at + 20))[0];
        const end = endOf(ticks, () => text.indexOf(ticks, at + ticks.length));
        if (end > 0) {
          put(wrap("code", marked(text.slice(at + ticks.length, end).trim())), end + ticks.length - at);
          continue;
        }
        held += ticks;
        at += ticks.length;
        continue;
      }
      const picture = c === "!" && text[at + 1] === "[";
      if (c === "[" || picture) {
        const from = at + (picture ? 1 : 0);
        const end = closes(text, from, "[", "]");
        const last = end > 0 && text[end + 1] === "(" ? closes(text, end + 1, "(", ")") : -1;
        if (last > 0) {
          const label = text.slice(from + 1, end);
          const target = text.slice(end + 2, last).trim().replace(/^<(.*)>$/, "$1").replace(/\s+["'(].*$/s, "");
          const url = web(target);
          const html = deeper(label || "picture", { links: false });
          if (how.tags === false || how.links === false) put(html, last + 1 - at);
          else if (url) put(link(url, html, label), last + 1 - at);
          // not on the web: a file, mostly
          else put(`${html} <span class="meta">(${marked(target)})</span>`, last + 1 - at);
          continue;
        }
      }
      const mark = (c === "*" || c === "_") && (text[at + 1] === c ? c + c : c);
      if (mark) {
        const inWord = mark !== "**" && /[\p{L}\p{N}]/u.test(text[at - 1] ?? "");
        const end = inWord || /\s|^$/.test(text[at + mark.length] ?? "") ? -1
          : endOf(mark, () => ends(text, at + mark.length, mark));
        if (end > 0) {
          const inner = deeper(text.slice(at + mark.length, end));
          put(wrap(mark.length === 2 ? "strong" : "em", inner), end + mark.length - at);
          continue;
        }
        held += mark;
        at += mark.length;
        continue;
      }
    }
    // <https://example.com>: the brackets are a mark too
    if (how.marks && c === "<") {
      const inside = addressAt(text, at + 1);
      if (inside && text[at + 1 + inside.text.length] === ">") {
        const html = marked(inside.text);
        put(how.tags === false || how.links === false ? html : link(inside.url, html, inside.text), inside.text.length + 2);
        continue;
      }
    }
    const address = how.links === false ? null : addressAt(text, at);
    if (address) {
      const html = marked(address.text);
      put(how.tags === false ? html : link(address.url, html, address.text), address.text.length);
      continue;
    }
    // a whole word at once: nothing begins inside one
    const word = /^(?:[\p{L}\p{N}]+|[\s\S])/u.exec(text.slice(at, at + 200))[0];
    held += word;
    at += word.length;
  }
  flush();
  return out;
}

export const linked = (text) => flow(String(text ?? ""), {});

/* ————— a whole report ————— */

const FENCE = /^ {0,3}(`{3,}|~{3,})/;
const HEADING = /^ {0,3}(#{1,6})\s+(.+?)\s*#*\s*$/;
const RULE = /^ {0,3}([-*_])(?:[ \t]*\1){2,}[ \t]*$/;
const QUOTE = /^ {0,3}>\s?/;
const ITEM = /^(\s*)([-*+•]|\d{1,4}[.)])(?:\s+(.*)|$)/;
const TABLE_RULE = /^\s*\|?\s*:?-+:?\s*(?:\|\s*:?-+:?\s*)*\|?\s*$/;

const blank = (line) => !line?.trim();
const indent = (line) => /^\s*/.exec(line)[0].replace(/\t/g, "    ").length;
const isTable = (lines, i) => lines[i].includes("|") && TABLE_RULE.test(lines[i + 1] ?? "") && lines[i + 1].includes("|");
const begins = (lines, i) => FENCE.test(lines[i]) || HEADING.test(lines[i]) || RULE.test(lines[i])
  || QUOTE.test(lines[i]) || ITEM.test(lines[i]) || isTable(lines, i);

function cells(line) {
  const out = [""];
  const row = line.trim().replace(/^\|/, "").replace(/\|$/, "");
  for (let i = 0; i < row.length; i++) {
    if (row[i] === "\\" && row[i + 1] === "|") { out[out.length - 1] += "|"; i++; }
    else if (row[i] === "|") out.push("");
    else out[out.length - 1] += row[i];
  }
  return out.map((cell) => cell.trim());
}

function blocks(lines, how, depth = 0) {
  const out = [];
  const text = (s) => flow(s, how);
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (blank(line)) { i++; continue; }
    const fence = FENCE.exec(line)?.[1];
    if (fence) {
      const from = ++i;
      const end = (l) => { const f = FENCE.exec(l)?.[1]; return f && f[0] === fence[0] && f.length >= fence.length && l.trim() === f; };
      while (i < lines.length && !end(lines[i])) i++;
      out.push(`<pre><code>${marked(lines.slice(from, i).join("\n"))}</code></pre>`);
      i++;
      continue;
    }
    const heading = HEADING.exec(line);
    if (heading) {
      const level = Math.min(6, Math.max(4, heading[1].length + 2));
      out.push(`<h${level}>${text(heading[2])}</h${level}>`);
      i++;
      continue;
    }
    if (RULE.test(line)) { out.push("<hr>"); i++; continue; }
    if (isTable(lines, i)) {
      const head = cells(line);
      const row = (tag, all) => `<tr>${head.map((_, n) => `<${tag}>${text(all[n] ?? "")}</${tag}>`).join("")}</tr>`;
      const body = [];
      for (i += 2; i < lines.length && !blank(lines[i]) && lines[i].includes("|"); i++) body.push(row("td", cells(lines[i])));
      out.push(`<div class="words-table"><table><thead>${row("th", head)}</thead><tbody>${body.join("")}</tbody></table></div>`);
      continue;
    }
    if (QUOTE.test(line) && depth < DEEPEST) {
      const inner = [];
      for (; i < lines.length && !blank(lines[i]) && (QUOTE.test(lines[i]) || !begins(lines, i)); i++) inner.push(lines[i].replace(QUOTE, ""));
      out.push(`<blockquote>${blocks(inner, how, depth + 1)}</blockquote>`);
      continue;
    }
    if (ITEM.test(line) && depth < DEEPEST) {
      const [html, next] = list(lines, i, how, depth);
      out.push(html);
      i = next;
      continue;
    }
    const said = [line.trim()];
    for (i++; i < lines.length && !blank(lines[i]) && !begins(lines, i); i++) said.push(lines[i].trim());
    out.push(`<p>${said.map(text).join("<br>")}</p>`);
  }
  return out.join("");
}

/// The list that begins at line `i`, and the line after it. What stands under an item, further in than
/// its mark, is the item's: lines, code, another list.
function list(lines, i, how, depth) {
  const numbered = (mark) => /\d/.test(mark);
  const first = ITEM.exec(lines[i]);
  const at = indent(lines[i]);
  const items = [];
  while (i < lines.length) {
    const item = ITEM.exec(lines[i]);
    if (!item || RULE.test(lines[i]) || indent(lines[i]) > at + 1 || indent(lines[i]) < at || numbered(item[2]) !== numbered(first[2])) break;
    const inner = [item[3] ?? ""];
    for (i++; i < lines.length; i++) {
      if (blank(lines[i])) {
        // a blank line ends the item unless more of it follows, further in
        if (blank(lines[i + 1]) || indent(lines[i + 1]) <= at + 1) break;
        inner.push("");
      } else if (indent(lines[i]) > at + 1) {
        inner.push(lines[i]);
      } else if (begins(lines, i)) {
        break;
      } else {
        inner.push(lines[i].trim());
      }
    }
    const under = inner.slice(1).filter((l) => !blank(l)).map(indent);
    const cut = under.length ? Math.min(...under) : 0;
    const box = /^\[([ xX])\]\s+/.exec(inner[0]);
    const mark = box ? (box[1] === " " ? "☐ " : "☑ ") : "";
    const all = [inner[0].slice(box?.[0].length ?? 0), ...inner.slice(1).map((l) => l.slice(Math.min(cut, /^\s*/.exec(l)[0].length)))];
    // one paragraph is the item itself; anything more is drawn as it would be by itself
    const html = blocks(all, how, depth + 1).replace(/^<p>([\s\S]*?)<\/p>/, "$1");
    items.push(`<li>${mark}${html}</li>`);
    // the list goes on after one blank line when its next item follows
    if (blank(lines[i]) && ITEM.test(lines[i + 1] ?? "") && indent(lines[i + 1]) === at) i++;
  }
  const start = numbered(first[2]) ? parseInt(first[2], 10) : 1;
  const tag = numbered(first[2]) ? "ol" : "ul";
  return [`<${tag}${start === 1 ? "" : ` start="${start}"`}>${items.join("")}</${tag}>`, i];
}

const lined = (text) => String(text ?? "").replace(/\r\n?|[\u2028\u2029\u0085\u000b\u000c]/g, "\n").split("\n");

/// `own`: see `flow`, for a note of the owner's.
export const report = (text, own) => blocks(lined(text), { marks: true, own });

/// The last line of a text that was cut, without the marks whose end went with the rest.
function unfinished(line) {
  let text = line.replace(/!?\[([^[\]]*)(?:\]\([^()\s]*)?$/, "$1");
  for (const mark of ["`", "**", "__"]) {
    if (many(text, mark) % 2) text = text.slice(0, text.lastIndexOf(mark)) + text.slice(text.lastIndexOf(mark) + mark.length);
  }
  return text;
}

/// A report's words in one line, without headings' and lists' marks and without links: the beginning of
/// one, cut short with "…", as well. A table is left out of it where there is anything else.
export const plain = (text) => {
  const all = String(text ?? "").trimEnd();
  const cut = all.endsWith("…");
  const lines = lined(cut ? all.slice(0, -1) : all);
  if (cut) lines.push(unfinished(lines.pop()));
  const row = (line) => /^\s*\|/.test(line);
  const words = lines.filter((line) => !blank(line) && !FENCE.test(line) && !RULE.test(line) && !TABLE_RULE.test(line));
  const said = words.some((line) => !row(line)) ? words.filter((line) => !row(line))
    : words.map((line) => cells(line).filter(Boolean).join(" "));
  // a heading and a list's items stand apart from what follows, where no full stop does it
  const apart = (line) => HEADING.test(line) || ITEM.test(line);
  return said.map((line, i) => {
    const text = (HEADING.exec(line)?.[2] ?? ITEM.exec(line)?.[3] ?? line.replace(QUOTE, "")).trim();
    const after = i + 1 === said.length ? "" : (apart(line) || apart(said[i + 1])) && /[^.!?:;,…]$/.test(text) ? " · " : " ";
    return flow(text, { marks: true, tags: false }) + after;
  }).join("") + (cut ? "…" : "");
};
