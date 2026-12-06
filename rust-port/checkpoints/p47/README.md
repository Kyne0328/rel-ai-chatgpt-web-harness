# P47 backend/MCP verification

The [Linux backend build](../../backend/README.md) uses disposable files and
profiles for these checks. They cover bounded behaviors, not full parity with
the released app or platform installers.

## Read byte boundaries

A tagged replay selects one line of one exact file at a 1,000-byte cap. It
checks CRLF, clipping before a multibyte UTF-8 character, and an actual
replacement character already present in the source. It checks returned
byte counts and full source digests without returning neighboring lines.

## Scoped session and HTTP Search

The stdio smoke opens a modern discovery frame, sends the initialized
notification, and issues two exact-range reads with JSON IDs `"7"` and `7`.
It checks that replies remain distinct and that EOF is clean.

The tagged HTTP Search replay returns one ordered row at a cap of one, with
a bounded count of two and truncation reported. The uncapped-for-this-fixture
control returns all three rows. File order precedes line order for these
two plain ASCII filenames, which are created and granted in reverse order.

## Dashboard onboarding

Fresh and configured synthetic profiles return the expected read-only
onboarding flags. The Rust GET checks do not create an onboarding file.

## JavaScript Impact boundary

The semicolonless-import probe records a remaining difference from v1.3.0:
the Rust Impact reader sees only the first line, so it cannot distinguish
end-of-file from a continuation with import attributes. It keeps refusing
that form while retaining the tested semicolon-terminated results.

## TypeScript declaration lookup

Ordinary local stdio Inspect now locates one matching top-level interface or
type alias in a single already-granted `.d.ts` file under a visible ASCII
label, at an 8 KiB cap. The file must fit the supported declaration syntax.
It returns the declaration span and full-file SHA-256, not source text,
members, type expressions, or results from other files.

The tagged replay checks four declaration spans with and without a result
cap, including multiline declarations and Unicode column positions. General
`.ts` is still unsupported by this tool. The existing Rust path and HTTP
connector inventory are unchanged.
