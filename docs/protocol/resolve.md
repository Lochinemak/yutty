# Resolving effective SSH settings for a host

The vault stores a host as a sparse record. Whatever the host leaves unset
comes from the `groupConfigs` of its group and that group's ancestors, from a
referenced identity and key, and from a few synced settings. This document
describes how the desktop combines those sources into the values it actually
dials and authenticates with, so that Yutty connects to a synced host the
same way the desktop does.

This document is not about sync. It reads a materialized snapshot (see
materialize.md) and writes nothing back. Conventions, MUST/SHOULD wording and
the citation rules are the ones in [README.md](README.md). All `path:line`
references point into Netcatty at commit `b2658ab7e`.

Main sources: `domain/groupConfig.ts` (group defaults), `domain/sshAuth.ts`
(identity and key resolution), `domain/host.ts` (load-time normalization,
keepalive), `domain/credentials.ts` (encrypted placeholders),
`components/terminal/runtime/createTerminalSessionStarters.ts` (connect
options), `rust/crates/netcatty-ssh/src/auth.rs` (method order).

## 1. Pipeline

Every desktop connect path (terminal, SFTP, tunnels, tray) builds the
effective host through one shared function
(`application/app/AppSideEffects.tsx:1406-1425`,
`domain/terminalHostResolution.ts:45-62`). The full pipeline is:

```
connect(host_id, snapshot):
    H  = normalize_host(snapshot.hosts[host_id])                  # §2
    GC = [normalize_group(c) for c in snapshot.groupConfigs]       # §2
    D  = group_defaults(H.group or "", GC)                         # §3.1–3.2
    E  = overlay(H, D, snapshot.settings)                          # §3.3–3.6
    E  = attach_proxy_profile(E, snapshot.proxyProfiles)           # §3.6
    A  = resolve_auth(E, snapshot.keys, snapshot.identities)       # §4
    hops = [resolve chain host (same steps)
            for id in E.hostChain.hostIds]                         # §9
    plan = connection_plan(E, A, hops, snapshot.settings)          # §5–§8
```

The desktop never writes `E` or `A` back into the vault. Yutty MUST NOT write
them back either (§11).

## 2. Load-time normalization

When the desktop loads hosts and group configs, including hosts that arrive
by sync, it rewrites a few legacy authentication shapes
(`application/state/useVaultState.ts:739`, `:1203`). Hosts written by a
current desktop are already normalized. Yutty SHOULD apply the same rewrite
in memory before it resolves anything, and MUST NOT persist the result.

**Host hostname** (`domain/host.ts:419-421`): always, the hostname becomes
its first word: trim it, then cut at the first whitespace. Whitespace here is
JavaScript's (`\s`, `String.prototype.trim`), which includes U+FEFF and
excludes U+0085. `" a b "` dials `a`. An absent hostname becomes `""`.

**Host** (`domain/host.ts:437-468`). Apply these rules only when
`authPolicyVersion` is not `1`:

```
if authMethod == "password" and (useSshAgent == true or identityFileId
        or identityFilePaths non-empty
        or (savePassword != false and password is empty/absent)):
    authMethod = absent                # the old default never meant "password only"
elif authMethod is absent and useSshAgent != true:
    if identityFilePaths non-empty:              authMethod = "key"
    elif no identityFileId and password non-empty: authMethod = "password"
authPolicyVersion = 1                  # always, after the rules above
```

**Group config** (`domain/groupConfig.ts:15-25`). If `authMethod` is absent
and the group has a non-empty `password` but no `identityId`, no
`identityFileId` and no `identityFilePaths`, then `authMethod = "password"`.

## 3. Group defaults

### 3.1 Which configs apply

A host's `group` is a `/`-separated path. Split it on `/` and drop empty
segments. The ancestors are then the prefixes of 1, 2, … n segments, each
joined back with a single `/`. A config applies to an ancestor when its
`path` is **exactly** equal to that joined string
(`domain/groupConfig.ts:95-101`). As a result:

* A host in `"/A//B/"` uses the configs for `A` and `A/B`.
* A config stored as `"A/"` or `"/A"` never matches anything.
* `"AB"` is not a descendant of `"A"`. Matching works on segments, not string
  prefixes.
* A host with no group, or with `""`, gets no group defaults. The global
  proxy default of §3.6 still applies.
* `customGroups`, the list of folders, plays no part. A config whose folder is
  missing from `customGroups` still applies.

### 3.2 Folding ancestors (nearest wins, merged per field)

The configs are folded from the root down to the host's own group. A field set
on a deeper config replaces the same field from a shallower one. Fields the
deeper config leaves unset survive from shallower configs. The SSH credential
fields are the exception: they move together as one bundle.

```
CRED = {username, password, savePassword, authMethod,
        identityFileId, identityFilePaths}                  # the "manual" set
M = {}
for each ancestor config C, root first:
    if C.identityId is not undefined:          # any value, "" included
        remove CRED from M
    elif any CRED field of C is not undefined:
        if M.identityId is truthy: remove CRED from M
        remove identityId from M
    (same rule for telnetIdentityId vs {telnetUsername, telnetPassword})
    for each member (k, v) of C, except path and notes:
        if v is undefined: skip
        if k is theme/fontFamily/fontSize/fontWeight and C.<k>Override == false: skip
        if k == proxyProfileId: remove proxyConfig from M
        if k == proxyConfig:    remove proxyProfileId from M
        M[k] = v
    remove each <x>Override from M where C.<x>Override == false
```

(`domain/groupConfig.ts:90-181`.) Consequences, all checked against the
oracle:

* `A{identityId:i, username:u}` with `A/B{password:p}` gives `{password:p}`.
  The inherited identity and everything that came with it are dropped.
* `A{username:u, identityFileId:k}` with `A/B{password:p}` gives
  `{username:u, identityFileId:k, password:p}`. Manual fields merge with
  manual fields.
* `A{username:u, password:p}` with `A/B{identityId:i}` gives `{identityId:i}`.
* A child `identityId: ""` clears an inherited identity and its bundle, and
  leaves `identityId: ""` in the result.
* A JSON `null` counts as set. A child `username: null` overrides the parent
  and is carried along as `null`.
* `path` and `notes` are never inherited. `order` is copied but means nothing
  for a connection.

### 3.3 Overlay onto the host: which fields, and what counts as "set"

Only these fields can be inherited by a host
(`domain/groupConfig.ts:183-192`): `username, password, savePassword,
authMethod, identityId, identityFileId, identityFilePaths, port, protocol,
deviceType, agentForwarding, x11Forwarding, proxyProfileId, proxyConfig,
hostChain, startupCommand, startupCommandRunMode, legacyAlgorithms,
skipEcdsaHostKey, algorithms, environmentVariables, charset, moshEnabled,
moshServerPath, etEnabled, etPort, telnetEnabled, telnetPort,
telnetIdentityId, telnetUsername, telnetPassword`, the four
theme/font fields with their `*Override` flags, and `backspaceBehavior`.

The following are **never** inherited from a group, even when a group config
object carries them: `keepaliveInterval`, `keepaliveCountMax`,
`keepaliveOverride`, `requiresMfa`, `totp`, `useSshAgent`, `identityAgent`,
`identitiesOnly`, connection timeouts, `hostname`, and `loginScriptId`.
`loginScriptId` is declared on `GroupConfig` but is missing from the
inheritable list.

For each inheritable field `k`, the host value counts as **unset**, and the
group value `D[k]` is copied in if it is not `undefined`, when the host value
is:

* absent or `undefined`,
* `null`, or
* exactly `""`, except for `identityId`, `telnetIdentityId`, `telnetUsername`
  and `telnetPassword`. For those four an empty string is a deliberate
  "none" and blocks inheritance (`domain/groupConfig.ts:194-200`, `:311-318`).

Any other value counts as set. That includes `0`, `false`, `[]`, `{}`, the
whitespace string `"  "` and `"root"`. The overlay is shallow, so a host
`hostChain: {hostIds: []}` blocks the group's chain.

### 3.4 The credential-bundle gate

The overlay of §3.3 skips every field in `CRED ∪ {identityId}`
(`domain/groupConfig.ts:244-255`, `:298`) when either of these holds:

1. the host has a truthy `identityId`, or
2. the group defaults carry a truthy `identityId` **and** either the host's
   `identityId === ""` or the host has manual credentials.

A host *has manual credentials* when it has no truthy `identityId` and at
least one of the following is true:

* its `username`, after trimming, is non-empty and not `"root"` (the old
  default username does not count as a choice);
* `authPolicyVersion == 1` and `authMethod` is set;
* `password !== undefined` (so `""` and `null` count);
* `savePassword === false`;
* `identityFileId` is truthy;
* `identityFilePaths` is non-empty.

Because every normalized host has `authPolicyVersion == 1` (§2), any host
with an explicit `authMethod` opts out of a group identity. If the group
defaults have no identity, the gate stays open and manual fields inherit one
by one. For example, a host with `username:"bob"` in a group with
`{username, password}` keeps `bob` and still inherits the group password.

One more credential rule applies: the group `password` is not inherited when
the host itself has `savePassword === false` (`:303`). The fields are
processed in table order, and `password` comes before `savePassword`. So a
*group* `savePassword:false` does not stop the group's own password from
being inherited (oracle-confirmed).

### 3.5 Protocol-specific exclusions

(`domain/groupConfig.ts:271-302`.) These depend on the host's **own**
`protocol`:

* `serial`: the SSH credential fields are not inherited.
* `local`: credentials, SSH transport flags, `startupCommand` and `deviceType`
  are not inherited.
* `vnc`/`rdp`: the above plus `port`, `protocol` and `telnetEnabled` are not
  inherited.
* `x11Forwarding` is inherited only when the effective transport is plain
  SSH.

### 3.6 Proxy

Yutty dials HTTP CONNECT and SOCKS5 proxies (forwarding.md §2). Which proxy
a connection uses, and when it is refused, is decided here and in §9.

* `proxyProfileId` from the group is inherited only when the host has no
  `proxyConfig` and the group value is truthy. `proxyConfig` from the group is
  inherited only when the host has no `proxyProfileId` at all
  (`:305-308`). "Has" means the key is present with any value, `""` and
  `null` included: the desktop tests `!== undefined`.
* A host with `directProxy === true` drops every proxy, whether its own,
  inherited from a group, or the global default (`:323`). A group with
  `directProxy === true` likewise clears any parent group's proxy and is
  inherited by hosts that do not set their own proxy or `directProxy: false`,
  suppressing the global default for those hosts as well.
* Otherwise, when there is still no proxy, the global default
  `settings.defaultProxyProfileId` applies. The value is trimmed, and `""`
  means none (`domain/groupConfig.ts:324-327`,
  `application/syncPayload.ts:600-603`, `:918-923`). A default that names no
  saved profile is ignored, not refused (`domain/groupConfig.ts:64-76`).
* `proxyProfileId` is then expanded into `proxyConfig` from `proxyProfiles`
  (`domain/proxyProfiles.ts:204-215`). A profile ID that refers to no profile
  stays unexpanded, and the desktop refuses to connect ("saved proxy is
  missing", `createTerminalSessionStarters.ts:360-366`). The profile's
  `identityId` supplies its username and password
  (`domain/proxyProfiles.ts:140-163`).

## 4. Identity and key resolution

Input: the effective host `E`. The identity is
`identities[id == E.identityId]`, looked up only when `E.identityId` is
truthy (`domain/sshAuth.ts:126-194`):

```
I = E.identityId ? find identity : none          # dangling id → none
username = first non-empty of trim(I.username), trim(E.username), ""
selected = I.authMethod or E.authMethod or
           (E.useSshAgent == true                   → "auto"
            E.identityFilePaths non-empty           → "key"
            E.authPolicyVersion == 1 and no E.identityFileId → "auto"
            else                                    → none)
keyId    = selected == "password" ? none
         : (I.keyId or E.identityFileId or none)     # truthy-or chain
key      = keys[id == keyId] (may be missing)
password = I.password if I has a password member that is not undefined/null,
           else E.password                          # "??" semantics
method   = "auto"                     if selected == "auto"
         = selected                   if keyId and selected in {key, certificate}
         = key.certificate ? "certificate" : "key"   if keyId
         = selected                   if selected
         = "password"                 if password truthy
         = "auto"
passphrase = key.passphrase if truthy else none
```

The precedence works out as follows:

* An **identity overrides the host** for username (when the identity's
  username is non-empty), `authMethod` and password (whenever the identity
  has one, even `""`). For the key it comes first in the chain. An identity
  that lacks a field falls through to the host's own value: no `keyId` means
  `E.identityFileId` is used, and no `password` means `E.password` is used.
  Because of §3.4, those host values are almost always the host's own and not
  the group's.
* A **dangling `identityId`** silently falls back to the host fields. The
  desktop's editor marks such a host as lacking credentials
  (`domain/sshAuth.ts:388-405`), but the connect path proceeds anyway.
* `authMethod:"password"` suppresses the key entirely, even when
  `identityFileId` is set.
* A `keyId` whose key is missing still yields method `key`, with no key
  material.
* Key fields that are used: `privateKey`, `passphrase`, `certificate`,
  `publicKey`, `source`, `filePath`, `type`. `savePassphrase` is UI and
  persistence bookkeeping and is not read at connect time.
* `source:"reference"` keys have an empty `privateKey` and a `filePath` that
  is local to the device that wrote it. The desktop sends only the path
  (`createTerminalSessionStarters.ts:124-141`, `domain/sshAuth.ts:180-182`).
* A host's own `identityFilePaths`, which are also device-local paths, are
  used only when **no** `keyId` was resolved and the method is not
  `password` (`createTerminalSessionStarters.ts:645-651`).

A credential the user types into the auth prompt overrides all of the above:
username, method, password, key and passphrase
(`createTerminalSessionStarters.ts:332-344`).

## 5. Auth method semantics and what is offered

Allowed values are `"auto" | "password" | "key" | "certificate"` for hosts and
groups, and `"password" | "key" | "certificate"` for identities
(`domain/models/connection.ts:160`, `:350`).

**Before dialing** (`components/terminal/useTerminalEffects.ts:895-909`): if
there is no password, no resolved `keyId` and an empty username, the desktop
asks the user for credentials and does not connect. In every other case an
empty username becomes `"root"`
(`createTerminalSessionStarters.ts:347`).

**Credential plan** (`createTerminalSessionStarters.ts:346-353`, `:776-841`):

```
pw  = usable(A.password)          # §7: placeholder → none
pp  = usable(A.passphrase)
keyMaterial = usable(key.privateKey) or reference/local paths or agent
              (ignored when method == password, unless useSshAgent == true)
if method == password and A.password is a placeholder and no pw: prompt user
if method in {key, certificate} and key is a placeholder/unreadable
   and no keyMaterial and no pw:                                prompt user
if keyMaterial:
    attempt(key + pw)                       # first try
    on auth failure and pw: attempt(pw only, agent off)
else:
    attempt(pw or nothing)
```

**Within one attempt**, the backend orders the methods like this
(`rust/crates/netcatty-ssh/src/auth.rs:1-11`, `:72-92`):

| method | order |
| --- | --- |
| `auto` | publickey → keyboard-interactive → password |
| `password` | password → keyboard-interactive. With `requiresMfa: true`, keyboard-interactive comes first |
| `key`, `certificate` | publickey → keyboard-interactive (never the `password` method) |

* Publickey candidates come in this order: the inline key, with its
  certificate if any, then identity files, then the local agent. Default
  `~/.ssh/id_*` files and the agent are tried in `auto`, and in `key` mode
  only when nothing explicit was configured (`auth.rs:316-319`, `:383-398`).
  All of these candidates are desktop-local.
* Keyboard-interactive answers prompts automatically. A prompt that looks
  like an OTP prompt gets a code generated from `totp.uri`, unless
  `totp.autoSubmit === false`, and `totp.promptPattern` adds an extra regex
  for recognizing such prompts. A prompt that looks like a password prompt
  gets the saved password, at most once across KI and password. Anything else
  goes to the user (`auth.rs:874-909`). The TOTP config is not sent at all
  when `uri` is blank or is a placeholder (`domain/totpConfig.ts:5-17`).
* So with `key`/`certificate` the saved password still reaches the server, but
  only as an answer to a keyboard-interactive password prompt.
* An encrypted key whose passphrase is missing or wrong is prompted for, up to
  3 times (`auth.rs:27`).

`savePassword: false` means the user chose not to store a password. The
desktop editor drops the password on save
(`components/HostDetailsPanel.tsx:628`). The flag also blocks group password
inheritance (§3.4) and suppresses sudo autofill (`domain/sshAuth.ts:230`).
The connect path does **not** check the flag itself. If a password is present
anyway, it is offered.

## 6. Defaults

* **Port**: `E.port || 22` (`createTerminalSessionStarters.ts:709`). The
  values `0`, `null`, `""` and absent all mean 22. However, `0`, unlike
  absent, `null` and `""`, also blocks a group port (§3.3). The desktop
  editor stores no port when a group port exists and the user did not change
  it (`components/HostDetailsPanel.helpers.ts:41-53`).
* **Username**: §5. The order is identity, then host (after group overlay),
  then a prompt or `"root"`.
* **Transport**: computed from the effective host
  (`domain/terminalProtocol.ts:7-13`):

  ```
  if protocol set and != "ssh": that protocol
  elif moshEnabled: "mosh"
  elif etEnabled:  "et"
  elif hostname == "localhost": "local"     # even with protocol "ssh"
  else: "ssh"
  ```

  The launcher then dispatches on that value
  (`components/terminal/useTerminalEffects.ts:858-893`): `plugin:*`,
  `serial`, `local`, `telnet`, `mosh`, `et`, `vnc` and `rdp` have their own
  branches, and **every other value goes down the SSH path**, including `""`
  (which the function returns for a host with `protocol: ""` and no group
  protocol) and unknown strings. Yutty treats `""` as SSH like the desktop,
  and refuses unknown strings, which is stricter.

  `protocol` can be inherited from a group, but a group may only set `ssh` or
  `telnet`. A pure-SSH client MUST treat as unsupported: `telnet`, `serial`,
  `local`, `vnc`, `rdp`, any `plugin:*`, and `mosh`/`et`. The last two start
  over SSH but need their own client. Offering plain SSH for them would be a
  Yutty choice that the desktop does not make. On the desktop, a host named
  `localhost` without mosh/et opens a **local shell**, not an SSH session.

## 7. Encrypted placeholders

Secrets in the sync payload are normally plaintext, protected by the sync
envelope (envelope.md). Device-bound ciphertext gets into a vault in two
ways:

* `enc:v1:` comes from Electron `safeStorage`. A device that could not
  decrypt its local copy may have uploaded the blob.
* `enc:v2:` comes from the Tauri build's local AES-GCM field cipher. Its key
  lives in the OS keychain (`rust/crates/netcatty-store/src/lib.rs:10-14`,
  `credentials.rs:127-150`). It is meant to be stored only locally.

The desktop decides that a value is an unusable placeholder
(`domain/credentials.ts:87-104`) only when **all** of these hold:

* the value starts with `enc:v1:`;
* the rest is strict base64 (`[A-Za-z0-9+/]+` with trailing `=` padding);
* the decoded bytes begin with `v10` or `v11` and are at least 31 bytes long,
  or at least 19 bytes long with a length congruent to 3 mod 16. A Windows
  DPAPI header of 20 bytes followed by at least 1 more byte also qualifies.

A placeholder is replaced by "no value" at the connection boundary
(`sanitizeCredentialValue`, `:111-116`). This applies to host, identity and
group passwords, key `privateKey`/`passphrase`, proxy passwords and
`totp.uri`. If the selected method then has nothing usable, the desktop asks
the user to re-enter the secret (§5). The desktop also refuses to upload a
payload that contains one (`application/state/useAutoSync.ts:445-452`), and
strips recognized ones from downloaded payloads before applying them
(`domain/credentials.ts:203-259`, `application/syncPayload.ts:1387-1390`).

The desktop's renderer does **not** recognize `enc:v2:`. It also does not
recognize `enc:v1:` strings that fail the byte checks. The desktop would send
such a value as a literal password (oracle-confirmed). Yutty therefore
deliberately behaves differently and is stricter:

* Yutty MUST treat any string that starts with `enc:v1:` or `enc:v2:` in
  `password`, `telnetPassword`, `passphrase`, `privateKey`, a proxy
  `password` or `totp.uri` as **no saved secret**. It MUST NEVER send it to a
  server, use it as a key or passphrase, or generate a TOTP code from it.
* Yutty MUST NOT rewrite, clear or "repair" such a field during sync. The
  field belongs to whoever wrote it. Yutty changes it only when the user
  enters a new secret for that entity, and then MUST store plaintext in the
  vault. Yutty MUST NEVER write its own Android Keystore ciphertext into a
  synced field.
* A `keys` entry whose `privateKey` is empty or a placeholder has no usable
  key material. Treat it like a missing key.

## 8. Keepalive, timeouts and other global inputs

Keepalive is per hop (`domain/host.ts:383-398`):

```
G = settings.terminalSettings  (synced subset; application/syncPayload.ts:280-292, :525-528)
gi = G.keepaliveInterval ?? 30 ; gc = G.keepaliveCountMax ?? 10
   (defaults: domain/models/terminal.ts:593-594, createTerminalSessionStarters.ts:192-197)
if host.keepaliveOverride != true:  (interval, countMax) = (gi, gc)
else: interval = host.keepaliveInterval ?? gi ; countMax = host.keepaliveCountMax ?? gc
interval 0 = keepalive disabled
```

Each of the two values falls back on its own. Groups never supply keepalive
(§3.3). Note that `settings.terminalSettings` in the snapshot holds only the
values the uploading desktop last had. A desktop that receives it copies only
the keys that are present into its local settings
(`application/syncPayload.ts:800-811`).

Timeouts are host-only (`domain/sshConnectionTimeouts.ts:25-36`):
`sshTcpConnectTimeoutSeconds` defaults to 20 and
`sshAuthReadyTimeoutSeconds` defaults to 120. A value is accepted only if it
is a finite number in 1..3600, rounded. Anything else gets the default.

`verifyHostKeys` is **not** synced. It is a local setting with default
`true`. `legacyAlgorithms`, `skipEcdsaHostKey` and `algorithms` (lists for
`kex`, `cipher`, `hmac`, `serverHostKey` and `compress`; a non-empty list
replaces the offered list) are inheritable host transport options.

## 9. Jump hosts

`E.hostChain.hostIds`, which may be inherited, lists hops ordered from the
client outward. Each hop is a vault host resolved independently with its
**own** group, identity, keys, port default, `"root"` default and keepalive
(`domain/terminalHostResolution.ts:173-196`,
`createTerminalSessionStarters.ts:419-504`).

* A hop ID that is missing, or a hop whose protocol is not `ssh`, `mosh`,
  `et` or absent, makes the desktop refuse to connect. It does not skip the
  hop (`createTerminalSessionStarters.ts:173-181`, `:305-320`).
* A user-typed override never applies to hops.
* A hop whose saved credentials are placeholders and has nothing else usable
  aborts the connection with an error. There is no prompt.

### 9.1 Proxies on a route

Before dialing, the desktop checks the proxy setting of the target and of
every hop, whether or not that setting will be used, in this order
(`createTerminalSessionStarters.ts:305-460`). The first failure refuses the
connection:

1. Every hop exists and can serve as one (above).
2. The target, then every hop: a `proxyProfileId` that did not expand into a
   `proxyConfig` (§3.6) means "saved proxy missing".
3. The target, then every hop: a `proxyConfig.identityId` that names no
   identity means "proxy identity missing".
4. The target, then every hop: that identity has an empty (trimmed) username
   or an empty password means "proxy identity incomplete". A placeholder
   password counts as present here.

Then the proxy is chosen. Only the **first** hop (the target itself when
there are no hops) is dialed through a proxy; later hops are reached over a
`direct-tcpip` channel of the previous one and never use one:

* the first jump host's own `proxyConfig`, if it is complete (`host` non-empty
  after trimming and `port` an integer 1..65535; for `type: "command"`, a
  non-empty `command`);
* otherwise the target's `proxyConfig`, whatever its state.

The chosen proxy's credentials come from its identity when `identityId` is
set, otherwise from the config itself. A username with a placeholder
password means "proxy password unreadable" and refuses.

Yutty then refuses what the desktop would hand to its dialer but Yutty cannot
dial: `type: "command"` (Android cannot run a proxy command) and a chosen
proxy that is incomplete or of an unknown type (the desktop's dialer would
fail on it). conformance/route.test.ts checks all of this against the
desktop's own functions on random vaults.

## 10. Worked example (oracle output)

```
groupConfigs: [{path:"Prod", identityId:"idOps", port:2222},
               {path:"Prod/DB", startupCommand:"sudo -i"}]
identities:   [{id:"idOps", username:"ops", authMethod:"key", keyId:"kOps"}]
keys:         [{id:"kOps", privateKey:"…", passphrase:"kp", source:"imported"}]

h1 {username:"root", group:"Prod/DB"}
   → port 2222, user "ops", method key, key kOps, passphrase "kp", startup "sudo -i"
h2 {username:"alice", password:"pw", group:"Prod/DB"}
   → manual creds, identity skipped: port 2222, user "alice", method auto,
     password "pw" (auto: publickey/agent first, then KI, then password)
h3 {username:"", port:22, identityId:"", authMethod:"password", group:"Prod/DB"}
   → port 22, no identity, no password, no username → desktop prompts
```

## 11. Edge cases & test ideas

* Group `"/A//B/"` vs config paths `"A"`, `"A/B"`, `"A/"`, `"AB"` (§3.1).
* Ancestor identity with a child that sets any manual field. Ancestor manual
  fields with a child identity. Child `identityId: ""`. Child field `null`.
* Host `username` set to each of `""`, `"root"`, `"  "`, `null`,
  `"bob"`, in a group with `{identityId}` and in a group with
  `{username, password}`.
* Host `password` set to `""` or `null` with a group identity: the bundle is
  skipped, and no group password is inherited either.
* Host `authMethod:"key"` without `authPolicyVersion`: resolve before and
  after §2 normalization. Before normalization the group identity applies;
  after it, it does not.
* Group `{password, savePassword:false}`: the host inherits both. Host
  `savePassword:false`: no group password.
* Host `port: 0` in a group with `port: 2222` → dials 22.
* Host `hostChain: {hostIds: []}` blocks the group chain. A chain with a
  telnet hop or a deleted hop → refuse.
* Identity with `password: ""` vs absent. Identity `key` without `keyId` on a
  host with `identityFileId`. Dangling `identityId`.
* `authMethod:"password"` together with `identityFileId` → no key.
  `identityFileId` pointing to a certificate key → method `certificate`, or
  `key` when explicitly selected.
* Placeholders: `enc:v1:` + the base64 of `"v10"`+16 bytes (desktop: a
  placeholder); +17 bytes (desktop: plaintext!); `enc:v1:djEw`; `enc:v2:…`
  (desktop: plaintext). Yutty treats all of them as "no secret" and must not
  modify them on the next sync round trip.
* `keepaliveOverride` true with only `keepaliveInterval: 0` → (0, global
  count). Override false with host values → global values. Synced settings
  with no `terminalSettings` → (30, 10).
* `hostname: "localhost"` with protocol `ssh` → the desktop opens a local
  shell.
* Proxy: host `directProxy` with group proxy and global default; group
  profile ID that does not exist → refuse.

The oracle scripts used for this document call `resolveGroupDefaults`,
`applyGroupDefaults`, `resolveHostAuth`, `sanitizeHost`,
`sanitizeGroupConfig`, `isEncryptedCredentialPlaceholder`,
`resolveHostKeepalive`, `resolveEffectiveTerminalProtocol` and
`resolveTerminalChainHosts`. They run under `tsx` from outside the
repository.

## 12. Minimum subset for a mobile SSH client

**Honour** (to connect the way the desktop does):

1. §2 host normalization of `authMethod`/`authPolicyVersion`, and the group
   password-only rule, in memory only.
2. §3.1 segment-exact ancestor matching, and §3.2 root-to-leaf folding with
   the credential-bundle resets.
3. §3.3 "unset" = absent/`undefined`/`null`/`""`, with `""` counting as set for
   `identityId`. Inherit at least `username, password, savePassword,
   authMethod, identityId, identityFileId, port, protocol, hostChain,
   startupCommand, environmentVariables, charset, legacyAlgorithms,
   skipEcdsaHostKey, algorithms, agentForwarding`.
4. The §3.4 bundle gate, including the `"root"` exception and the
   `savePassword:false` rule.
5. §4 identity → host precedence with `||` for username/key and `??` for
   password, the `password` method suppressing keys, and certificate
   inference.
6. §5: prompt when there is no username, password or key. Otherwise default
   the username to `"root"`. Method order per `authMethod`, `requiresMfa`,
   TOTP auto-answer, and one password fallback after a key failure.
7. §6 port `|| 22`. Refuse every transport other than SSH (and treat
   `localhost` hosts as non-SSH, or ask the user).
8. §7: treat `enc:v1:`/`enc:v2:` as no secret.
9. §8: per-host keepalive override with independent fallbacks to
   `settings.terminalSettings`, then 30/10. Timeouts 20 s/120 s.
10. §9: resolve each hop independently, and refuse on a missing hop or one
    that is not SSH.
11. Proxy: §3.6 and §9.1. When the effective host ends up with a proxy that
    Yutty cannot honour, refuse. It MUST NOT silently connect direct.

**Ignore at connect time, but preserve untouched**: `identityFilePaths`,
reference keys' `filePath`, `useSshAgent`, `identityAgent`,
`identitiesOnly`, `addKeysToAgent`, `useKeychain`, `x11Forwarding`, `mosh*`,
`et*`, `telnet*`, `serialConfig`, `local*`, `rdpDomain`, theme and font
fields, `deviceType`, `pluginConnection`, `managedSourceId`, `savePassphrase`,
deprecated `proxy`, `hostChaining` and `envVars`, and every unknown member.
Every placeholder value MUST also be preserved. As mutations.md requires,
any host or group upsert must round-trip all members it received.
