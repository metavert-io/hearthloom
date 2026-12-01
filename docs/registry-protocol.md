# The ember registry protocol

**Status:** protocol 1, read API v1. This is the contract a Hearthloom node's
registry client follows, and the contract anyone may implement to run a
compatible ember registry. Everything here is a GET of a file: a registry can
be a dynamic service or a folder of static files.

A registry adds three things to embers and nothing else. It is always
optional: a node with no registry configured is fully functional, and
sideloading a folder or zip stays supported.

1. **Discovery:** a list of embers people can search.
2. **Integrity:** publisher Ed25519 signatures over the package's sha256, and
   the registry's own approval signatures.
3. **Curation:** which versions the registry approved, for whom (anyone, or
   hosted instances), and which it withdrew.

Rules for growth: protocol 1 only ever gains fields. Clients ignore fields
they don't know, and behaviour is chosen by a field being present, never by
a version string. A breaking change would bump `protocol` and the `v1` path
segment.

Sections marked **(newer)** are optional additions. A registry that doesn't
publish them keeps working with every node; an older node ignores them.

---

## 1. Discovery

```
GET {root}/.well-known/hearth-registry
```

```json
{
  "registry": "hearthloom-public",
  "protocol": 1,
  "apiVersion": "v1",
  "base": "https://registry.example/registry/v1",
  "signatureAlg": "ed25519",
  "releasePayload": "hearth-ember-release.v1",
  "counterSign": { "keyId": "ed25519:…", "publicKey": "<base64 Ed25519 public key>" },

  "keys": "https://registry.example/registry/v1/keys.json",
  "snapshot": "https://registry.example/registry/v1/snapshot.json",
  "revocations": "https://registry.example/registry/v1/revocations.json",
  "static": true,
  "policy": "https://registry.example/terms/",
  "security": "https://registry.example/security/"
}
```

- `base` is where the read API lives. Without a discovery document a client
  uses `{root}/registry/v1`.
- `counterSign.publicKey` is the key that makes v1 approvals (§3.3); empty
  when the registry doesn't approve.
- **(newer)** `keys`, `snapshot`, `revocations`: absolute URLs of the signed
  files in §4. `static: true` says the registry ignores query strings, so
  clients must filter the index themselves (they should anyway). `policy` and
  `security` are pages for people.

## 2. Read API

Unauthenticated and cacheable. Every path is relative to `base`.

### `GET {base}/index?q=&context=`

```json
{ "embers": [EmberSummary], "total": 2 }
```

`EmberSummary = { name, displayName, description, publisher, latestVersion,
cloudEligible, tags?, homepage?, sourceUrl?, status, updatedAt,
contributes?, knowledgeOnly? }`

- A dynamic registry may filter by `q` (case-insensitive substring of name,
  display name and description) and `context=cloud` (only `cloudEligible`).
  A static one returns the whole list. **Clients filter by both themselves.**
- `contributes` (`{recipes: [{path, title}], skills: [{path, title}]}`) and
  `knowledgeOnly` describe text-only embers for galleries.

### `GET {base}/embers/{name}`

```json
{ "ember": EmberSummary, "versions": [VersionSummary] }
```

`VersionSummary = { version, scopes, artifactSha256, artifactSize,
countersigned, publishedAt }` — listed, approved versions only, newest first.
`ember.latestVersion` is always one of them.

A static registry serves this at `embers/{name}/index.html` (JSON despite the
name), because `embers/{name}` is also the folder holding the version
records. Hosts answer `embers/{name}` with a redirect to `embers/{name}/`;
clients follow redirects and don't rely on the content type.

### `GET {base}/embers/{name}/{version}`

```json
{
  "name": "…", "version": "1.2.0", "protocol": 1, "scopes": ["read"],
  "publisher": "…",
  "manifest": { "…": "the package's hearthember.json, verbatim" },
  "artifactSha256": "<hex>", "artifactSize": 12345,
  "signature":   { "alg": "ed25519", "keyId": "ed25519:…", "sig": "<base64>" },
  "countersign": { "alg": "ed25519", "keyId": "ed25519:…", "sig": "<base64>",
                   "approvedAt": "2026-12-01T10:00:00Z", "operator": "<handle>" },
  "download": "https://registry.example/packages/<sha256>.zip",
  "publishedAt": "…",

  "approvals": [Approval],
  "class": "text",
  "source": { "repository": "https://…", "commit": "<sha>", "url": "<where the bytes came from>" }
}
```

- `download` is absolute and may point anywhere; the bytes are checked by
  sha256, never trusted by address.
- `countersign` is `null` when the version isn't approved this way.
- **(newer)** `approvals` (§3.4), `class` (`text`: knowledge-only, no program,
  pages or public files; `code`: anything else) and `source` (provenance; for
  people and CI, not checked by nodes).

### `GET {base}/publishers/{handle}`

```json
{
  "handle": "…", "displayName": "…",
  "keys": [ { "keyId": "ed25519:…", "alg": "ed25519", "publicKey": "<base64>" } ],

  "retiredKeys": [ { "keyId": "…", "alg": "ed25519", "publicKey": "…", "retiredAt": "…" } ],
  "revokedKeys": [ { "keyId": "…", "alg": "ed25519", "publicKey": "…", "revokedAt": "…", "reason": "…" } ],
  "identity": { "github": { "id": 123456, "login": "…" }, "domain": "example.com" }
}
```

- `keys` are the publisher's **active** keys. Older nodes read only these.
- **(newer)** `retiredKeys` still verify releases published before
  `retiredAt` (a key retired in good standing doesn't strand old releases).
  `revokedKeys` verify nothing, and an installed ember signed with one is
  flagged. `identity` says how the registry knows who the publisher is.

## 3. Signatures

All keys are Ed25519; public keys and signatures are standard base64.

- **keyId** (registry-facing name of a key): `ed25519:` + the first 20
  characters of the unpadded base64url SHA-256 of the 32 public-key bytes.
- **fingerprint** (what a node records and compares): `ed25519:` + the first
  32 hex digits of the SHA-256 of the 32 public-key bytes.

Signed payloads are line-based text, each line ending in `\n`, with no
trailing spaces. They are frozen: change a byte and every signature fails.

### 3.1 Publisher keys

A publisher makes a key pair once (`hearthloom ember keygen`) and registers
the public key with the registry. The private key never leaves their
machine.

### 3.2 Release signature (`hearth-ember-release.v1`)

```
hearth-ember-release.v1
name=<name>
version=<version>
protocol=<n>
scopes=<scopes, sorted, joined by commas>
sha256=<hex sha256 of the package zip>
publisher=<handle>
```

`signature.sig = base64(Ed25519_sign(publisher key, payload))`, made by
`hearthloom ember sign`. The verifier rebuilds the payload from the version
record and the package's own sha256.

### 3.3 Approval v1 (`hearth-ember-approval.v1`)

```
hearth-ember-approval.v1
sha256=<hex>
approvedAt=<RFC 3339 UTC, whole seconds, Z>
operator=<handle>
```

Signed with the key in discovery's `counterSign`. It says only "this registry
approved these exact bytes". Clients show it as **registry-approved**.

### 3.4 Approval v2 (`hearth-ember-approval.v2`) (newer)

```
hearth-ember-approval.v2
name=<name>
version=<version>
sha256=<hex>
publisher=<handle>
publisherKey=<fingerprint of the key the release is signed with>
class=<text|code>
audience=<public|hosted>
reviewed=<human|auto>
approvedAt=<RFC 3339 UTC, whole seconds, Z>
approver=<handle>
```

`Approval = { alg, keyId, sig, class, audience, reviewed, approvedAt,
approver }`; the client rebuilds the payload from the record and the
approval's fields.

- `audience=public`: listed for anyone. Signed by a key in `keys.json`'s
  `approval` role.
- `audience=hosted`: may run on hosted instances. Signed by the hosted
  provider's own key (a hosted node is configured with it), never inherited
  from an earlier version.
- `reviewed=human` means a person reviewed this version; only then does a
  client say **registry-reviewed**.

A registry that publishes v2 approvals keeps publishing v1 `countersign` for
older nodes.

## 4. Signed registry files (newer)

`keys.json`, `snapshot.json` and `revocations.json` share one envelope:

```json
{ "payload": "<a JSON document, as a string>",
  "signatures": [ { "keyId": "ed25519:…", "sig": "<base64>" } ] }
```

Each signature is over the bytes of

```
hearth-registry-signed.v1
<type>
<payload>
```

(two lines and the payload string verbatim, no trailing newline added). The
payload's own `type` must equal `<type>`. Verifiers check the signature
before parsing the payload.

### 4.1 `keys.json` — type `hearth-registry-keys.v1`, signed by a root key

```json
{ "type": "hearth-registry-keys.v1", "registry": "https://registry.example",
  "version": 3, "issuedAt": "…", "expires": "…",
  "root":     [ { "keyId": "…", "publicKey": "…" } ],
  "approval": [ { "keyId": "…", "publicKey": "…" } ],
  "snapshot": [ { "keyId": "…", "publicKey": "…" } ] }
```

- A node pins a registry's root (by fingerprint, shipped in the binary for a
  named registry, or remembered at first use). `keys.json` must carry a
  signature by a pinned root key.
- To rotate the root, a new `keys.json` lists the new root under `root` and
  the outgoing one under `retiredRoot`, and is signed by both. A node checks
  the signature against roots it trusts (built in, or named by the last list
  it verified), then trusts only the roots the new list names: a root a list
  drops stops counting.
- `version` never goes down; a node refuses a lower one than it has seen.
- Discovery's `counterSign.publicKey` must be one of the `approval` keys.

### 4.2 `snapshot.json` — type `hearth-registry-snapshot.v1`, signed by a snapshot key

```json
{ "type": "hearth-registry-snapshot.v1", "registry": "https://registry.example",
  "version": 418, "issuedAt": "…", "expires": "…",
  "files": { "index": "<sha256 hex>", "embers/x": "…", "embers/x/1.0.0": "…",
             "publishers/p": "…", "keys.json": "…", "revocations.json": "…" } }
```

- Re-signed at least daily, expiring after about a week, `version` rising
  each time.
- `files` maps every read-API path (relative to `base`, as the client asks
  for it) to the sha256 of the bytes served there.
- A node that pins this registry checks that the snapshot is signed by a
  `snapshot` key, hasn't expired, isn't older than the last it saw, and that
  every read-API file it uses hashes to its entry. Any failure refuses the
  install or update.

### 4.3 `revocations.json` — type `hearth-registry-revocations.v1`, signed by an approval key

```json
{ "type": "hearth-registry-revocations.v1", "registry": "https://registry.example",
  "version": 7, "issuedAt": "…",
  "entries": [ { "name": "x", "version": "1.0.0", "sha256": "…",
                 "action": "yanked", "reason": "…", "at": "…" } ],
  "revokedKeys": [ { "publisher": "p", "fingerprint": "ed25519:…", "reason": "…", "at": "…" } ] }
```

- `version: "*"` covers every version of the ember; `sha256` is optional and,
  when present, narrows the entry to those bytes.
- `yanked`: don't install it or update to it. An installed copy keeps
  running; the owner is told.
- `blocked`: as yanked, and an installed copy is switched off, its key
  revoked and anything it brought (recipes, skills) un-adopted. Its data is
  kept. On a self-hosted node the owner may switch it back on explicitly; a
  hosted node doesn't allow that.
- A node with a registry configured reads this file at install and update,
  when its owner checks, and about once a day.

## 5. What a node does

1. **Resolve.** Fetch `embers/{name}`; take `latestVersion` unless a version
   is named. Refuse a name or version that isn't plain (`[a-z0-9-]` names,
   semver versions).
2. **Fetch and hash.** Fetch the version record and `download`; the bytes'
   sha256 must equal `artifactSha256`.
3. **Publisher signature.** Find `signature.keyId` among the publisher's
   `keys` (or a `retiredKeys` entry retired after `publishedAt`), rebuild the
   release payload and verify. A revoked key fails.
4. **Package matches the release.** The zip's manifest has the same name,
   version and scopes as the signed record.
5. **Approvals.** Verify v1 `countersign` against discovery's key, and v2
   `approvals` against `keys.json` (public) or the hosted key (hosted). A
   hosted node installs only versions approved for `hosted` (or, from a
   registry with no v2 approvals, v1-countersigned and `cloudEligible`), and
   nothing declaring `placement: local`.
6. **Continuity.** An update signed by a different key fingerprint, or a
   different publisher, than the installed version is shown as such and
   needs the owner's explicit consent; a scripted `--yes` refuses it.
7. **Show and ask.** The consent screen shows what the package asks for and
   what changed; the owner's grant is the ceiling.
8. **Install** exactly as a sideloaded package.

A 404 on any newer file means a registry that doesn't publish it: carry on,
and say so where it matters ("this registry doesn't publish removals").

## 6. Running a static registry

Any static host works. On GitHub Pages:
- add `.nojekyll` so `.well-known` is served;
- serve `embers/{name}` as `embers/{name}/index.html` (Pages redirects the
  bare path);
- keep packages under your own domain (for example `/packages/<sha256>.zip`)
  so moving hosts never changes a `download` address nodes have seen.
