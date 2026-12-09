# Proxies, jump hosts and port forwarding

Which proxy and which jump hosts a connection uses is decided in
[resolve.md](resolve.md) §3.6 and §9. This document covers how Yutty dials
them, the port-forwarding rules the desktop saves, and how Yutty runs them.
As elsewhere, Netcatty is described from observed behaviour; `path:line`
references are citations into the Netcatty repository, not code to port.

## 1. Port-forwarding rules (`portForwardingRules`)

A vault collection of entities (crdt-state.md), each:

| Field | Meaning |
| --- | --- |
| `id` | Entity id. |
| `label` | Shown name. Empty: the desktop shows `"<type> <localPort>"`. |
| `order` | Optional list position, ascending. Rules without one follow, by `createdAt`. |
| `type` | `local`, `remote` or `dynamic`. |
| `localPort` | `local`/`dynamic`: the port listened on here. `remote`: the port the **server** listens on. |
| `bindAddress` | Where that listener binds. Empty means `127.0.0.1`. |
| `remoteHost`, `remotePort` | `local`: the destination, connected from the server. `remote`: the destination, connected from the client. Absent for `dynamic`. |
| `hostId` | The SSH host the rule runs through, resolved as any connection (resolve.md), jump hosts and proxy included. |
| `autoStart` | Start when the desktop launches. Yutty ignores it: a phone has no "launch" that should open listeners. |
| `autoReconnect` | Reconnect after the connection drops (§4). |
| `status`, `error` | Runtime state. Never persisted by the desktop; Yutty never reads or writes them. |
| `createdAt`, `lastUsedAt` | Timestamps. |

The desktop's validation (`domain/portForwardingAgentOps.ts:19-90`) accepts a
port only as an integer 1..65535, a numeric string counting as its number,
and requires `remoteHost` and `remotePort` for `local` and `remote`. A rule
that fails any of those, names an unknown `type`, or names a host that is not
in the vault is listed by Yutty with the reason and cannot be started.

**Yutty does not write this collection.** Rules are edited on the desktop.
Starting a rule on the phone changes nothing in the vault: not `status`, not
`lastUsedAt`.

## 2. Dialing the first hop

The first hop of a route (the target when there are no jump hosts) is
reached over TCP, directly or through the chosen proxy. Every later hop is
reached through a `direct-tcpip` channel opened on the previous hop's
connection, with originator `127.0.0.1:0`, and the SSH handshake runs over
that channel.

* **HTTP:** `CONNECT host:port HTTP/1.1` with a `Host` header of the same
  authority (IPv6 literals in brackets). With a username, a
  `Proxy-Authorization: Basic base64(user ":" password)` header, an absent
  password being empty. Any 2xx status is success. The reply is read byte by
  byte up to the blank line, because the SSH server speaks first and its
  banner may follow in the same packet.
* **SOCKS5** (RFC 1928): offer "no authentication", plus
  username/password (RFC 1929) when a username is set. CONNECT with the
  address as an IPv4 or IPv6 address when it is one, otherwise as a domain
  name for the proxy to resolve. A non-zero reply code fails the dial.

The proxy dial counts against the hop's 20-second connect timeout.

## 3. Timeouts and prompts

Each hop has its own 20-second connect timeout (TCP, proxy, SSH handshake)
and its own 120-second authentication timeout. Time spent waiting for the
user, on a host-key question, a password or a keyboard-interactive prompt,
does not count towards either: the clock stops while a prompt is open and
resumes when it is answered. The desktop behaves the same way.

Each hop checks its own host key against Yutty's known hosts, keyed by that
hop's `hostname:port` as seen from the hop before it, and authenticates on
its own. A failure on a jump host is reported with that host's name. When
the user cancels or rejects a key, that is what is reported, whichever hop
asked.

Closing the target connection closes its jump hosts, the target first, then
outward.

## 4. Running a forward

Each running rule has an SSH connection of its own: closing a terminal never
stops a forward, and a forward's reconnect never disturbs a terminal.

* **local:** listen on `bindAddress:localPort`. Each accepted connection
  opens `direct-tcpip` to `remoteHost:remotePort`, with the client's address
  as originator, and the bytes are copied both ways.
* **remote:** send `tcpip-forward` for `bindAddress:localPort` (the reply
  carries the port when 0 was asked). Each `forwarded-tcpip` channel the
  server opens for that port is connected to `remoteHost:remotePort` from
  here (`127.0.0.1` when `remoteHost` is empty), and accepted only once that
  connection succeeds. Stopping sends `cancel-tcpip-forward`.
* **dynamic:** a SOCKS5 server on `bindAddress:localPort`, like the
  desktop's: "no authentication" only, `CONNECT` only, all three address
  types. The reply is sent once the `direct-tcpip` channel opens: success
  with address `0.0.0.0:0`, or code 5 ("connection refused") when it cannot.
  Other commands get code 7 and other address types code 8. The request must
  arrive within 15 seconds.

A forward stops when the user stops it, when its listener fails, or when
the connection drops. With `autoReconnect`, a dropped connection is retried
up to 5 times, 3 seconds apart (the desktop's policy,
`infrastructure/services/portForwardingService.ts:79-80`). Only network
failures (unreachable, timeout, proxy, jump host) are retried. A rejected
key, failed authentication or a cancelled prompt ends the attempt.

## 5. Edge cases & test ideas

* Two jump hosts: three host-key prompts in order, the target's shell
  answers, and closing it closes all three connections
  (`rust/crates/yutty-ssh/tests/route.rs`).
* A wrong password on the middle hop: the error names that hop, and the
  first hop is closed.
* SOCKS5 and HTTP proxies with good and bad credentials; only the first hop
  goes through the proxy.
* local, dynamic and remote forwards over a two-hop route; a SOCKS target
  that refuses gets code 5; the connection stays up while a forward runs
  after the last shell closes; stopping frees the port at once.
* The connection dropping under a forward is reported as such and closes
  the listener.
* A prompt left open longer than the connect timeout does not time out.
