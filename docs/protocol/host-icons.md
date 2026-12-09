# Host icons: detected OS, manual override and colour

A host's icon in the desktop's lists is chosen from eight optional fields on
the host object. They are ordinary host fields: each is its own register in
the CRDT (see [crdt-state.md](crdt-state.md)), so a device writes only the
ones it changes. This document says what each field means, how a device
derives the picture from them, what it writes when the user changes the
icon, and how the operating system is detected after a connection.

## Fields

| Field | Type | Meaning |
| --- | --- | --- |
| `distro` | string | The OS last detected on the host (an *OS id*, below). Written by detection, never by the editor. |
| `distroMode` | `"auto"` \| `"manual"` | Whether the picture follows `distro` or the user's choice. Absent means `auto`. |
| `manualDistro` | string | The OS id the user picked. Read only while `distroMode` is `manual`; kept when the user goes back to `auto`. |
| `iconMode` | `"auto"` \| `"custom"` | `custom`: show the generic glyph `iconId` instead of any OS logo. |
| `iconId` | string | One of the glyph ids below. Ignored unless `iconMode` is `custom`. |
| `iconColorMode` | `"auto"` \| `"manual"` | Whether the background colour is overridden. |
| `iconColor` | string | One of the palette ids below. |
| `iconColorCustom` | string | A colour `#rrggbb` (six hex digits, either case). Wins over `iconColor`. |

Values of the wrong type or outside the listed sets are treated as absent.
Hosts without any of these fields are common and mean "auto everything".

### OS ids

Linux distributions: `linux` (generic), `ubuntu`, `debian`, `centos`,
`rocky`, `fedora`, `arch`, `alpine`, `amazon`, `opensuse`, `redhat`,
`almalinux`, `oracle`, `kali`, `alinux` (Alibaba Cloud Linux), `openeuler`.
Other systems: `macos`, `freebsd`, `windows`. Network equipment vendors:
`cisco`, `juniper`, `huawei`, `h3c`, `hpe`, `mikrotik`, `fortinet`,
`paloalto`, `zyxel`, `ruijie`.

The desktop's manual picker offers every id above except `windows`; Yutty
offers the same list.

### Normalizing a raw OS name

Detection and reading both pass names through one normalization: lowercase,
trim, then the first rule that matches wins.

1. `darwin`, or anything containing `macos`, `mac os` or `darwin kernel` → `macos`.
2. `windows`, `win32`, or a name starting with `openssh_for_windows` (exactly, or followed by `_`) → `windows`.
3. Contains `freebsd` → `freebsd`.
4. Substring tests, in this order: `ubuntu`; `debian`; `centos`; `rocky`;
   `fedora`; `arch` or `manjaro` → `arch`; `alpine`; `amzn`, `amazon` or
   `aws` → `amazon`; `opensuse`, `suse` or `sles` → `opensuse`; `red hat`,
   `redhat` or `rhel` → `redhat`; `almalinux`; `oracle`; `kali`;
   `openeuler` or `open euler` → `openeuler`; `alinux`, `aliyun` or
   `alibaba cloud` → `alinux`.
5. Exactly one of the vendor ids → itself.
6. Contains `linux` → `linux`.
7. Otherwise nothing (the empty string).

The order matters: `alinux` contains `linux`, `archlinux` contains `arch`.

## Deriving the picture

1. **Effective OS.** If `distroMode` is `manual`: `normalize(manualDistro)`,
   or `normalize(distro)` when that is empty. Otherwise `normalize(distro)`.
2. **Manual colour.** It applies when `iconColorMode` is `manual`, or when
   `iconColorMode` is absent (not `auto`) and `iconColor` or
   `iconColorCustom` is valid. Its value is `iconColorCustom` if valid, else
   the palette colour of `iconColor`, else palette `blue`.
3. **Picture.**
   * `iconMode` is `custom` and `iconId` is valid → that glyph, on the
     manual colour or else the glyph's default colour (table below).
   * Otherwise, the effective OS has a logo → the logo, on the manual colour
     or else the OS's brand colour.
   * Otherwise a generic server glyph.

Hosts of protocol `serial` show a USB glyph whatever the fields say.

### Glyphs and their default colours

| `iconId` | default | `iconId` | default |
| --- | --- | --- | --- |
| `server` | blue | `cpu` | indigo |
| `terminal` | slate | `hard-drive` | zinc |
| `database` | cyan | `network` | lime |
| `cloud` | sky | `wifi` | purple |
| `router` | orange | `lock` | rose |
| `shield` | green | `key` | amber |
| `code` | violet | `monitor` | sky |
| `box` | amber | `container` | teal |
| `globe` | teal | `activity` | red |
| `zap` | orange | `server-cog` | slate |

Yutty draws them with the Lucide icons of the same names.

### Palette

`blue` #2563EB, `green` #16A34A, `red` #DC2626, `amber` #B45309,
`purple` #9333EA, `cyan` #0891B2, `orange` #EA580C, `slate` #475569,
`violet` #7C3AED, `pink` #DB2777, `rose` #E11D48, `lime` #65A30D,
`teal` #0D9488, `sky` #0284C7, `indigo` #4F46E5, `zinc` #52525B
(Tailwind's 600 shades, except `amber`, which is 700).

Brand colours and logos are a matter of presentation and are not part of the
format; Yutty takes both from Simple Icons where it has them.

## What the editor writes

The editor has two independent choices.

**Source.**
* *Automatic*: `distroMode = "auto"`; `iconMode` and `iconId` removed.
  `manualDistro` is left as it is.
* *Manual, an OS logo X*: `distroMode = "manual"`, `manualDistro = X`;
  `iconMode` and `iconId` removed.
* *Manual, a glyph G*: `distroMode = "manual"`, `iconMode = "custom"`,
  `iconId = G`. `manualDistro` is left as it is.

**Colour.**
* *Automatic*: `iconColorMode`, `iconColor` and `iconColorCustom` removed.
* *Palette colour P*: `iconColorMode = "manual"`, `iconColor = P`,
  `iconColorCustom` removed.
* *Custom #rrggbb*: `iconColorMode = "manual"`, `iconColorCustom` set,
  `iconColor` removed.

When the colour is manual and the source is not a glyph, the desktop also
stores `iconMode = "auto"`; Yutty does the same so the two write the same
object. Only fields whose value changes are written.

## Detection

After an SSH login the desktop identifies the server's OS, without the user
asking, and stores the result in `distro` (normalized; it writes the field
only if the value differs). `distroMode` is not touched, so a manual choice
keeps showing while `distro` stays current underneath.

1. **The server's identification string** (`SSH-2.0-<software> …`, sent before
   key exchange). Software starting with `OpenSSH_for_Windows` → `windows`.
   Some software names identify network equipment (case-insensitive unless
   noted): `Cisco-`/`Cisco_`/`CiscoIOS_`/`CISCO_WLC` → `cisco`; `NetScreen`
   → `juniper`; `HUAWEI-`/`HUAWEI_`/`VRP-` → `huawei`; `H3C-`/`H3C_`/
   `Comware-`/`3Com OS` → `h3c`; `mpSSH_` → `hpe`; `ROSSSH` (exact case) →
   `mikrotik`; `FortiSSH_` → `fortinet`; `PaloAltoNetworks_`/`-` →
   `paloalto`; `Zyxel SSH` → `zyxel`; `RGOS_SSH` → `ruijie`. A match is the
   answer and nothing is run on the server.
2. **Otherwise** (OpenSSH, Dropbear and the rest) one command runs on a new
   exec channel of the existing connection:
   `cat /etc/os-release 2>/dev/null || uname -a`. From its output: the first
   line `ID=<id>` (quotes optional) gives the raw name; failing that, output
   starting with `Linux`, `Darwin` or `FreeBSD`. The raw name is normalized;
   an `ID=` line whose value normalizes to nothing still means `linux`.

Step 2 is skipped for hosts with `deviceType: "network"`, hosts whose stored
`distro` already is a vendor id, and servers known to allow only one channel
per connection: software containing one of `BHostSSH`, `TERM-SSHD`,
`CLOUDBILITY`, `CLOUDLINKER` or `russh` as a whole word (bounded by a
non-alphanumeric character or the end, case-insensitive). Failures (no exec
permission, timeout) leave `distro` as it was.

## Edge cases & test ideas

* `ID="rhel"` → `redhat`; `ID=archarm` → `arch`; `ID=alinux` → `alinux`, not `linux`.
* `ID=nixos` → `linux`. `Darwin myhost 23.1.0 …` → `macos`.
* A host with `iconColor: "teal"` and no `iconColorMode` shows teal.
* `iconColorMode: "auto"` with a valid `iconColor` shows the automatic colour.
* `iconMode: "custom"` with an unknown `iconId` shows the OS logo.
* `distroMode: "manual"` with an empty `manualDistro` shows the detected OS.
