# Private Linux picker descriptor contract

This is a proposal for owner-reviewed launcher wiring. The source in this
stage deliberately does not spawn, inherit a raw descriptor, change managed
stdin/stdout, bind any network endpoint, run GTK, or enable Dashboard create.

## Ownership across launch

- The real installed launcher creates two fresh anonymous pipes before an
  explicit managed-picker launch. Use nonblocking flags at the OS edge; mark
  **every new end close-on-exec by default**. Never give a picker descriptor to
  the renderer, via an ordinary input file, or to another launch generation.
- Direction 1: child owns the `PickWorkspaceFolder` writer; parent retains only
  the matching reader. Direction 2: parent retains the `Selected`/`Cancelled`
  writer; child owns only its matching reader. Parent drops its copies of the
  child ends immediately after owned spawn, also on failure. The existing
  startup stdout record and managed stdin EOF paths stay exactly separate.
- Stable safe Rust `Command` does not pass arbitrary new descriptors without
  assigning one of its existing three `Stdio` roles. A future audited Linux
  bootstrap can use its two already allocated source FD numbers instead of
  assuming fixed target slots are free. In the fork child only, apply a
  close-on-exec allowlist: mark every FD >=3 CLOEXEC (without closing the exec
  error pipe), clear CLOEXEC for only the two known channel ends, and leave
  0/1/2 as assigned by normal managed launch. No parent-global inheritable
  flags or reversible-by-hope FD scan. Fail if the required facilities are not
  available. This stage intentionally implements none of that unsafe boundary.
- Before admitting a picker, the managed child adopts the descriptors once,
  checks the roles/direction, the two separate pipe identities and nonblocking
  behavior, and immediately restores CLOEXEC. FIFO mode alone is not proof an
  FD is anonymous: origin must be the paired launcher-created pipes, with a
  Linux anonymous pipe identity check if the final adapter needs one. No
  inherited unrelated descriptor, route, broad path input, or weaker fallback.
- The native owner requires the current visible/active Dashboard window before
  presenting one modal, local-only, directory-only chooser. Only that retained
  chooser's explicit ACCEPT on the same still-owned window/document can send a
  path. Closing the window/transport, timeout, process exit, or generation loss
  closes/revokes the private picker. A closed generation is never repaired by
  searching later bytes or reusing an earlier response.

## Wire and scheduling

31-byte header: `RFP1` (4), kind (1), listener generation (16), serial u64 LE
(8), length u16 LE (2). Kinds: 1 pick (request direction, zero payload), 2
selected (reply direction only, 1–4,096 bytes of UTF-8 local path), 3 canceled
(reply, zero payload). One pending serial and one buffered frame at a time.
No cookie or workspace alias travels over this pipe. A request cannot carry a
path. Nonblocking partial I/O, WouldBlock and Interrupted do not complete a
frame; no dependency on PIPE_BUF atomicity. The future event-loop owner must
supply nonblocking descriptors or a managed worker, not call a blocking pipe
reader from GTK.

Append the separate approval broker after verified private receipt and
same-session check. The broker consumes one exact selected local folder before
one config create attempt; it proves no physical identity, root expansion, or
MCP grant. This stage does not add files to the installed paths, change the
Dashboard bundle, close any real user's window, or expose a production picker.

## Evidence

`rustc --edition 2024 --test -D warnings` runs the module directly on the
existing Rust 1.95 toolchain (no Cargo target). The composed proof source next to
exact copies of `folder_picker_channel.rs` and `folder_approval.rs` uses two
real anonymous `std::io::pipe()` pairs and a synthetic native callback. Its 11
tests include separate startup/EOF controls, fragmentation and terminal
protocol refusal, exact one-use approval, and closed transport revocation. It
is not an inherited-process, real native chooser, or deployed-port test.
