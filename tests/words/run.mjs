// Words others wrote, as the dashboard draws them: the real assets/words.js in Node. Web addresses are
// links that open beside the page, whatever stands around them; nothing else in the text becomes a tag, an
// attribute or a request.
// Node built-ins only. `cargo test` runs it (dashboard.rs,
// test_words_of_others_are_drawn_with_working_links_and_no_tags); by hand: node tests/words/run.mjs
import assert from "node:assert/strict";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const assets = process.env.ASSETS || path.resolve(here, "../../crates/hearthloom-daemon/assets");
const { linked, report, plain, host, marked } = await import(pathToFileURL(path.join(assets, "words.js")).href);

const REL = 'target="_blank" rel="noopener noreferrer nofollow"';
const a = (href, words = href) => `<a class="web-link" href="${href}" ${REL}>${words}</a>`;
const hrefs = (html) => [...html.matchAll(/ href="([^"]*)"/g)].map((m) => m[1]);
/// The text a reader sees.
const seen = (html) => html.split(/<[^>]*>/).join("").replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&quot;/g, '"')
  .replace(/&#39;/g, "'").replace(/&amp;/g, "&");

// — addresses in running text —
const ends = (text, ...links) => {
  assert.deepEqual(hrefs(linked(text)), links, text);
  assert.equal(seen(linked(text)), text, "the words stay as they were");
};
ends("Use the repository (github.com/example-org/tidewater), the list (github.com/example-org/awesome-tidewater) and more.",
  "https://github.com/example-org/tidewater", "https://github.com/example-org/awesome-tidewater");
ends("See https://example.com/a?b=c&d=e#f.", "https://example.com/a?b=c&d=e#f".replace(/&/g, "&amp;"));
ends("Read https://en.example.org/wiki/Harbour_(Town), then (https://example.com/x).",
  "https://en.example.org/wiki/Harbour_(Town)", "https://example.com/x");
ends("“https://example.com/x”, 'https://example.com/y'; https://example.com/z… then",
  "https://example.com/x", "https://example.com/y", "https://example.com/z");
ends("Example.com and www.example.org/, example.co.uk/shop: all three",
  "https://example.com/", "https://www.example.org/", "https://example.co.uk/shop");
ends("見て https://example.com/a。次は example.com/b、終わり", "https://example.com/a", "https://example.com/b");
ends("http://127.0.0.1:43278/#/desk", "http://127.0.0.1:43278/#/desk");
// not addresses
ends("Mail jane@example.com or jane.doe@example.com; open src/main.rs, README.md, v0.5.1, e.g. this, 3.5/4, and/or a.b");
ends("javascript:alert(1) data:text/html,x file:///etc/passwd ftp://example.com/x //example.com/x");
// a name before the @ hides where it goes
ends("https://example.com@evil.example/x https://user:pass@example.com/");
// an unseen character ends it, and is shown
const cut = linked("https://example.com/a\u202Eb");
assert.deepEqual(hrefs(cut), ["https://example.com/a"]);
assert.match(cut, /<mark class="unseen">⟦U\+202E⟧<\/mark>b$/);
ends("https://example.com/a⟦U+202E⟧b", "https://example.com/a");
// letters that only look like a site's own: where it goes is said
assert.match(linked("https://ex\u0430mple.com/"), /\(xn--exmple-4nf\.com\)/);

// — nothing of theirs becomes a tag —
const nasty = [
  '<img src=x onerror="alert(1)">', "<script>alert(1)</script>", '" onmouseover="alert(1)', "'><b>x</b>",
  'https://example.com/"onmouseover="alert(1)', "https://example.com/'onclick='x", "https://example.com/<b>x",
  '[x](https://example.com/" onclick="alert(1))', "[x](javascript:alert(1))", "[<img src=x>](https://example.com)",
  "![x](https://example.com/p.png)", "`<b>x</b>`", "```\n<b>x</b>\n```", "| <b>a</b> | b |\n|---|---|\n| <i>c</i> | d |",
  "# <b>x</b>", "> <b>x</b>", "- <b>x</b>", "[a](https://example.com/?q=<script>)", "**<b>x</b>**", "&lt;b&gt; &amp;amp;",
];
const OURS = /^<\/?(?:a|mark|span|p|br|hr|ul|ol|li|h[456]|pre|code|strong|em|blockquote|table|thead|tbody|tr|th|td|div)(?: (?:class|href|target|rel|start)="[^"<>]*")*>$/;
for (const text of nasty) {
  for (const html of [linked(text), report(text), plain(text)]) {
    for (const tag of html.match(/<[^>]*>?/g) ?? []) assert.match(tag, OURS, `${text} → ${html}`);
    for (const href of hrefs(html)) assert.match(href, /^https?:\/\//, text);
  }
}
assert.equal(seen(linked(nasty.join("\n"))), nasty.join("\n"));

// — a report —
assert.equal(report("DONE\nWrote it.\n\nMore."), "<p>DONE<br>Wrote it.</p><p>More.</p>");
assert.equal(report("## What I found\nTwo *good* and **one bad** in `a_b_c`"),
  "<h4>What I found</h4><p>Two <em>good</em> and <strong>one bad</strong> in <code>a_b_c</code></p>");
assert.equal(report("- one\n- two\n  - deeper\n- three\n\nafter"),
  "<ul><li>one</li><li>two<ul><li>deeper</li></ul></li><li>three</li></ul><p>after</p>");
assert.equal(report("3. one\n\n4. two\n   more of it\n\n   and a paragraph"),
  '<ol start="3"><li>one</li><li>two<br>more of it<p>and a paragraph</p></li></ol>');
assert.equal(report("- [ ] buy it\n- [x] read it"), "<ul><li>☐ buy it</li><li>☑ read it</li></ul>");
assert.equal(report("```js\nconst a = `b`; // **c**\n"), "<pre><code>const a = `b`; // **c**\n</code></pre>");
assert.equal(report("| A | B |\n|---|:-:|\n| 1 | x \\| y |\n| 2 |"),
  '<div class="words-table"><table><thead><tr><th>A</th><th>B</th></tr></thead><tbody><tr><td>1</td><td>x | y</td></tr>'
  + "<tr><td>2</td><td></td></tr></tbody></table></div>");
assert.equal(report("> quoted\n> - a\n\n---\nend"), "<blockquote><p>quoted</p><ul><li>a</li></ul></blockquote><hr><p>end</p>");
assert.equal(report("snake_case_name, 2 * 3 * 4, **open, a*b*c and \\*not this\\*"),
  "<p>snake_case_name, 2 * 3 * 4, **open, a*b*c and *not this*</p>");
// links: where one goes is in view unless its own words say it
assert.equal(report("[the list](https://example.com/list) **https://example.com/b_c_d**"),
  `<p>${a("https://example.com/list", "the list")} <span class="meta">(example.com)</span> <strong>${a("https://example.com/b_c_d")}</strong></p>`);
assert.equal(report("[https://example.com](https://evil.example/x)"),
  `<p>${a("https://evil.example/x", "https://example.com")} <span class="meta">(evil.example)</span></p>`);
assert.equal(report("[example.com/list](https://www.example.com/list)"), `<p>${a("https://www.example.com/list", "example.com/list")}</p>`);
assert.equal(report("[desk.js](assets/desk.js:12) ![A view](https://example.com/p.png \"t\")"),
  `<p>desk.js <span class="meta">(assets/desk.js:12)</span> ${a("https://example.com/p.png", "A view")} <span class="meta">(example.com)</span></p>`);
// what only the owner's own notes may hold stays text
assert.equal(report("[[Another note]] @[Priya] [ep:abcdef12]"), "<p>[[Another note]] @[Priya] [ep:abcdef12]</p>");
const own = (text, at) => (text.startsWith("[[", at) ? { html: "<i>note</i>", length: text.indexOf("]]", at) + 2 - at } : null);
assert.equal(report("see [[Another note]] **[[b]]**", own), "<p>see <i>note</i> <strong><i>note</i></strong></p>");

// — cut by whoever sent it —
for (const text of ["see https://example.com/li…", "see example.com/li…"]) assert.equal(linked(text), text, "half an address leads nowhere");
assert.equal(linked("see https://example.com/a and…"), `see ${a("https://example.com/a")} and…`);

// — in a row —
assert.equal(plain("# Done\n\n**Three** posts:\n- [one](https://example.com/1)\n- `two`\n\n| a | b |\n|---|---|"),
  "Done · Three posts: one · two");
assert.equal(plain("| a | b |\n|---|---|\n| 1 | **2** |"), "a b 1 2", "a table alone");
for (const [cut, said] of [["One **two thr…", "One two thr…"], ["**One** and **two…", "One and two…"], ["in `drafts/a…", "in drafts/a…"],
  ["see [the page](https://exa…", "see the page…"], ["see [the pa…", "see the pa…"], ["Yes.\n\n| | 2026 |\n|---|--…", "Yes.…"]]) {
  assert.equal(plain(cut), said, "a mark whose end was cut off");
}
assert.equal(report("at <https://example.com/a>."), `<p>at ${a("https://example.com/a")}.</p>`);
assert.equal(plain("at <https://example.com/a> and <b>"), "at https://example.com/a and &lt;b&gt;");

// — unseen characters —
assert.equal(marked("a\u200Bb"), 'a<mark class="unseen">⟦U+200B⟧</mark>b');
assert.equal(marked("a⟦U+200B⟧b"), marked("a\u200Bb"), "marked by the server already");
for (const text of ["⚠️ careful", "👨‍👩‍👧", "❤️‍🔥", "می‌خواهم", "🏴\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}", "1️⃣"]) {
  assert.equal(marked(text), text, "what writing needs isn't marked");
}
assert.match(marked("⚠\uFE0F\uFE0F"), /FE0F/, "one is enough");
assert.match(marked("pay\u200Cpal"), /200C/);

assert.equal(host("https://www.example.com/a"), "example.com");
assert.equal(host("mailto:a@example.com"), "");
assert.equal(linked(null) + report(undefined) + plain("") + host(null), "");

// — long and hostile text is still quick —
const started = Date.now();
for (const text of ["*".repeat(20000), "[".repeat(20000), "`".repeat(20000), "(".repeat(20000), "a.".repeat(20000), "_a".repeat(20000),
  "https://".repeat(5000), "> ".repeat(5000), "- ".repeat(5000), `${"x".repeat(60)}.`.repeat(500), "**a ".repeat(8000), "|".repeat(20000),
  "[a](".repeat(5000), "\\".repeat(20000), "  - a\n".repeat(5000), "| a |\n|---|\n".repeat(3000)]) {
  const from = Date.now();
  report(text); linked(text); plain(text);
  const took = Date.now() - from;
  assert.ok(took < 2000, `${text.slice(0, 12)}… took ${took} ms`);
}
console.log(`words: ok (${Date.now() - started} ms for the hostile ones)`);
