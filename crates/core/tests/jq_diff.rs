//! `providers::jq`, the jq 1.7.1 subset the compiled providers read their
//! captures with, against jq itself.
//!
//! - `jq_unit`: constants measured with jq 1.7.1 (below), on macOS and Linux.
//! - `stream_and_tail`, `slurp_all_or_nothing`: the document shapes.
//! - `jq_matches_jq` (Linux, `AIU_BASHREF=1`): every jq program of
//!   `reference/ai-utils/providers/{claude,grok,codex}.sh`, verbatim, and the
//!   probes of `jq_unit`, run by the real jq on a generated corpus and
//!   compared with the Rust composition that replaces it: stdout as bytes
//!   and the exit status.

#[macro_use]
mod support;

use ai_core::providers::jq::{self, Error, Opts, Run, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

// ── measured constants ─────────────────────────────────────────────────────

/// stdout and exit status of one jq run (stderr dropped).
type Out = (&'static [u8], i32);

struct Case {
    name: &'static str,
    input: &'static [u8],
    /// `jq -r '.x' F`
    x: Out,
    /// `jq -r '"\(.x)"' F`
    interp: Out,
    /// `jq -c . F`
    compact: Out,
    /// `jq -r 'to_entries[]|.key' F`
    keys: Out,
}

// Generated with Debian trixie's jq 1.7.1 (package 1.7.1-6+deb13u4, which
// prints `jq-1.7`), in the image `scripts/test-linux` uses:
//
//   docker run --rm rust:1.99 bash -c 'apt-get update -qq &&
//     apt-get install -y -qq jq && printf %b "$INPUT" > F &&
//     jq -r .x F; echo $?; jq -r "\"\\(.x)\"" F; echo $?;
//     jq -c . F; echo $?; jq -r "to_entries[]|.key" F; echo $?'
//
// for each input below, 2>/dev/null, the bytes escaped by a script. The
// differential re-runs every input against the real jq, so a constant that
// drifted from jq fails there too.
#[rustfmt::skip]
const CASES: &[Case] = &[
    Case { name: "number 0.10", input: b"{\"x\":0.10}\n", x: (b"0.10\n", 0), interp: (b"0.10\n", 0), compact: (b"{\"x\":0.10}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 1.0", input: b"{\"x\":1.0}\n", x: (b"1.0\n", 0), interp: (b"1.0\n", 0), compact: (b"{\"x\":1.0}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 1e3", input: b"{\"x\":1e3}\n", x: (b"1E+3\n", 0), interp: (b"1E+3\n", 0), compact: (b"{\"x\":1E+3}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number -0", input: b"{\"x\":-0}\n", x: (b"-0\n", 0), interp: (b"-0\n", 0), compact: (b"{\"x\":-0}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 1E+2", input: b"{\"x\":1E+2}\n", x: (b"1E+2\n", 0), interp: (b"1E+2\n", 0), compact: (b"{\"x\":1E+2}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 100000000000000000001", input: b"{\"x\":100000000000000000001}\n", x: (b"100000000000000000001\n", 0), interp: (b"100000000000000000001\n", 0), compact: (b"{\"x\":100000000000000000001}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 1.5e300", input: b"{\"x\":1.5e300}\n", x: (b"1.5E+300\n", 0), interp: (b"1.5E+300\n", 0), compact: (b"{\"x\":1.5E+300}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 1e1000", input: b"{\"x\":1e1000}\n", x: (b"1E+1000\n", 0), interp: (b"1E+1000\n", 0), compact: (b"{\"x\":1E+1000}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 0.0000001", input: b"{\"x\":0.0000001}\n", x: (b"1E-7\n", 0), interp: (b"1E-7\n", 0), compact: (b"{\"x\":1E-7}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 0.000001", input: b"{\"x\":0.000001}\n", x: (b"0.000001\n", 0), interp: (b"0.000001\n", 0), compact: (b"{\"x\":0.000001}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 1e-7", input: b"{\"x\":1e-7}\n", x: (b"1E-7\n", 0), interp: (b"1E-7\n", 0), compact: (b"{\"x\":1E-7}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 0e10", input: b"{\"x\":0e10}\n", x: (b"0E+10\n", 0), interp: (b"0E+10\n", 0), compact: (b"{\"x\":0E+10}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 0.000", input: b"{\"x\":0.000}\n", x: (b"0.000\n", 0), interp: (b"0.000\n", 0), compact: (b"{\"x\":0.000}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number -0.0", input: b"{\"x\":-0.0}\n", x: (b"-0.0\n", 0), interp: (b"-0.0\n", 0), compact: (b"{\"x\":-0.0}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 123456789012345678901234567890.123", input: b"{\"x\":123456789012345678901234567890.123}\n", x: (b"123456789012345678901234567890.123\n", 0), interp: (b"123456789012345678901234567890.123\n", 0), compact: (b"{\"x\":123456789012345678901234567890.123}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 1e999999999", input: b"{\"x\":1e999999999}\n", x: (b"1E+999999999\n", 0), interp: (b"1E+999999999\n", 0), compact: (b"{\"x\":1E+999999999}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 1e1000000000", input: b"{\"x\":1e1000000000}\n", x: (b"1.7976931348623157e+308\n", 0), interp: (b"1.7976931348623157e+308\n", 0), compact: (b"{\"x\":1.7976931348623157e+308}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number -1e1000000000", input: b"{\"x\":-1e1000000000}\n", x: (b"-1.7976931348623157e+308\n", 0), interp: (b"-1.7976931348623157e+308\n", 0), compact: (b"{\"x\":-1.7976931348623157e+308}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 12E2", input: b"{\"x\":12E2}\n", x: (b"1.2E+3\n", 0), interp: (b"1.2E+3\n", 0), compact: (b"{\"x\":1.2E+3}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 0.5e1", input: b"{\"x\":0.5e1}\n", x: (b"5\n", 0), interp: (b"5\n", 0), compact: (b"{\"x\":5}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 1e+0", input: b"{\"x\":1e+0}\n", x: (b"1\n", 0), interp: (b"1\n", 0), compact: (b"{\"x\":1}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 00", input: b"{\"x\":00}\n", x: (b"0\n", 0), interp: (b"0\n", 0), compact: (b"{\"x\":0}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 01", input: b"{\"x\":01}\n", x: (b"1\n", 0), interp: (b"1\n", 0), compact: (b"{\"x\":1}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 1.", input: b"{\"x\":1.}\n", x: (b"1\n", 0), interp: (b"1\n", 0), compact: (b"{\"x\":1}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number .5", input: b"{\"x\":.5}\n", x: (b"0.5\n", 0), interp: (b"0.5\n", 0), compact: (b"{\"x\":0.5}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number +1", input: b"{\"x\":+1}\n", x: (b"1\n", 0), interp: (b"1\n", 0), compact: (b"{\"x\":1}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number -", input: b"{\"x\":-}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "number 1e", input: b"{\"x\":1e}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "number 0x10", input: b"{\"x\":0x10}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "number nan", input: b"{\"x\":nan}\n", x: (b"null\n", 0), interp: (b"null\n", 0), compact: (b"{\"x\":null}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number NaN", input: b"{\"x\":NaN}\n", x: (b"null\n", 0), interp: (b"null\n", 0), compact: (b"{\"x\":null}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number -nan", input: b"{\"x\":-nan}\n", x: (b"null\n", 0), interp: (b"null\n", 0), compact: (b"{\"x\":null}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number NaN0", input: b"{\"x\":NaN0}\n", x: (b"null\n", 0), interp: (b"null\n", 0), compact: (b"{\"x\":null}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number NaN1", input: b"{\"x\":NaN1}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "number sNaN", input: b"{\"x\":sNaN}\n", x: (b"null\n", 0), interp: (b"null\n", 0), compact: (b"{\"x\":null}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number Infinity", input: b"{\"x\":Infinity}\n", x: (b"1.7976931348623157e+308\n", 0), interp: (b"1.7976931348623157e+308\n", 0), compact: (b"{\"x\":1.7976931348623157e+308}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number -Infinity", input: b"{\"x\":-Infinity}\n", x: (b"-1.7976931348623157e+308\n", 0), interp: (b"-1.7976931348623157e+308\n", 0), compact: (b"{\"x\":-1.7976931348623157e+308}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number inf", input: b"{\"x\":inf}\n", x: (b"1.7976931348623157e+308\n", 0), interp: (b"1.7976931348623157e+308\n", 0), compact: (b"{\"x\":1.7976931348623157e+308}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number INF", input: b"{\"x\":INF}\n", x: (b"1.7976931348623157e+308\n", 0), interp: (b"1.7976931348623157e+308\n", 0), compact: (b"{\"x\":1.7976931348623157e+308}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 1.5e-400", input: b"{\"x\":1.5e-400}\n", x: (b"1.5E-400\n", 0), interp: (b"1.5E-400\n", 0), compact: (b"{\"x\":1.5E-400}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number -1.5e-7", input: b"{\"x\":-1.5e-7}\n", x: (b"-1.5E-7\n", 0), interp: (b"-1.5E-7\n", 0), compact: (b"{\"x\":-1.5E-7}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 123.456e-10", input: b"{\"x\":123.456e-10}\n", x: (b"1.23456E-8\n", 0), interp: (b"1.23456E-8\n", 0), compact: (b"{\"x\":1.23456E-8}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 1234e-2", input: b"{\"x\":1234e-2}\n", x: (b"12.34\n", 0), interp: (b"12.34\n", 0), compact: (b"{\"x\":12.34}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 0.0e5", input: b"{\"x\":0.0e5}\n", x: (b"0E+4\n", 0), interp: (b"0E+4\n", 0), compact: (b"{\"x\":0E+4}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number -0e-3", input: b"{\"x\":-0e-3}\n", x: (b"-0.000\n", 0), interp: (b"-0.000\n", 0), compact: (b"{\"x\":-0.000}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 100e-2", input: b"{\"x\":100e-2}\n", x: (b"1.00\n", 0), interp: (b"1.00\n", 0), compact: (b"{\"x\":1.00}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 1e-1000000000", input: b"{\"x\":1e-1000000000}\n", x: (b"1E-1000000000\n", 0), interp: (b"1E-1000000000\n", 0), compact: (b"{\"x\":1E-1000000000}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 12e999999998", input: b"{\"x\":12e999999998}\n", x: (b"1.2E+999999999\n", 0), interp: (b"1.2E+999999999\n", 0), compact: (b"{\"x\":1.2E+999999999}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 12e999999999", input: b"{\"x\":12e999999999}\n", x: (b"1.7976931348623157e+308\n", 0), interp: (b"1.7976931348623157e+308\n", 0), compact: (b"{\"x\":1.7976931348623157e+308}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 1e9999999999", input: b"{\"x\":1e9999999999}\n", x: (b"1.7976931348623157e+308\n", 0), interp: (b"1.7976931348623157e+308\n", 0), compact: (b"{\"x\":1.7976931348623157e+308}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 1e-9999999999", input: b"{\"x\":1e-9999999999}\n", x: (b"0E-1147483646\n", 0), interp: (b"0E-1147483646\n", 0), compact: (b"{\"x\":0E-1147483646}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number -0e-9999999999", input: b"{\"x\":-0e-9999999999}\n", x: (b"-0E-1147483646\n", 0), interp: (b"-0E-1147483646\n", 0), compact: (b"{\"x\":-0E-1147483646}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 0e9999999999", input: b"{\"x\":0e9999999999}\n", x: (b"0E+999999999\n", 0), interp: (b"0E+999999999\n", 0), compact: (b"{\"x\":0E+999999999}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 15e-1147483647", input: b"{\"x\":15e-1147483647}\n", x: (b"2E-1147483646\n", 0), interp: (b"2E-1147483646\n", 0), compact: (b"{\"x\":2E-1147483646}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 25e-1147483647", input: b"{\"x\":25e-1147483647}\n", x: (b"3E-1147483646\n", 0), interp: (b"3E-1147483646\n", 0), compact: (b"{\"x\":3E-1147483646}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 95e-1147483647", input: b"{\"x\":95e-1147483647}\n", x: (b"1.0E-1147483645\n", 0), interp: (b"1.0E-1147483645\n", 0), compact: (b"{\"x\":1.0E-1147483645}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 5e-1147483647", input: b"{\"x\":5e-1147483647}\n", x: (b"1E-1147483646\n", 0), interp: (b"1E-1147483646\n", 0), compact: (b"{\"x\":1E-1147483646}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 4e-1147483647", input: b"{\"x\":4e-1147483647}\n", x: (b"0E-1147483646\n", 0), interp: (b"0E-1147483646\n", 0), compact: (b"{\"x\":0E-1147483646}\n", 0), keys: (b"x\n", 0) },
    Case { name: "number 1.2.3", input: b"{\"x\":1.2.3}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "number --1", input: b"{\"x\":--1}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "number 1e5e5", input: b"{\"x\":1e5e5}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "number .e1", input: b"{\"x\":.e1}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "number .", input: b"{\"x\":.}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "number infinit", input: b"{\"x\":infinit}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "top-level -0", input: b"-0\n", x: (b"", 5), interp: (b"", 5), compact: (b"-0\n", 0), keys: (b"", 5) },
    Case { name: "top-level 1e3", input: b"1e3\n", x: (b"", 5), interp: (b"", 5), compact: (b"1E+3\n", 0), keys: (b"", 5) },
    Case { name: "duplicate key keeps its first position, last value", input: b"{\"x\":1,\"y\":2,\"x\":3}\n", x: (b"3\n", 0), interp: (b"3\n", 0), compact: (b"{\"x\":3,\"y\":2}\n", 0), keys: (b"x\ny\n", 0) },
    Case { name: "duplicate key, nested", input: b"{\"a\":{\"k\":1},\"b\":2,\"a\":{\"j\":2}}\n", x: (b"null\n", 0), interp: (b"null\n", 0), compact: (b"{\"a\":{\"j\":2},\"b\":2}\n", 0), keys: (b"a\nb\n", 0) },
    Case { name: "ten keys keep insertion order", input: b"{\"k9\":9,\"k1\":1,\"k8\":8,\"k2\":2,\"k7\":7,\"k3\":3,\"k6\":6,\"k4\":4,\"k5\":5,\"k0\":0}\n", x: (b"null\n", 0), interp: (b"null\n", 0), compact: (b"{\"k9\":9,\"k1\":1,\"k8\":8,\"k2\":2,\"k7\":7,\"k3\":3,\"k6\":6,\"k4\":4,\"k5\":5,\"k0\":0}\n", 0), keys: (b"k9\nk1\nk8\nk2\nk7\nk3\nk6\nk4\nk5\nk0\n", 0) },
    Case { name: "non-ASCII, raw and escaped", input: b"{\"x\":\"caf\xc3\xa9 \xe2\x82\xac \xf0\x9f\x98\x80 \\u00e9 \\ud83d\\ude00\"}\n", x: (b"caf\xc3\xa9 \xe2\x82\xac \xf0\x9f\x98\x80 \xc3\xa9 \xf0\x9f\x98\x80\n", 0), interp: (b"caf\xc3\xa9 \xe2\x82\xac \xf0\x9f\x98\x80 \xc3\xa9 \xf0\x9f\x98\x80\n", 0), compact: (b"{\"x\":\"caf\xc3\xa9 \xe2\x82\xac \xf0\x9f\x98\x80 \xc3\xa9 \xf0\x9f\x98\x80\"}\n", 0), keys: (b"x\n", 0) },
    Case { name: "escaped control characters", input: b"{\"x\":\"a\\tb\\nc\\u0001d\\u001fe\\u007ff\\b\\f\\r/\\/\\\"\\\\\"}\n", x: (b"a\x09b\nc\x01d\x1fe\x7ff\x08\x0c\x0d//\"\\\n", 0), interp: (b"a\x09b\nc\x01d\x1fe\x7ff\x08\x0c\x0d//\"\\\n", 0), compact: (b"{\"x\":\"a\\tb\\nc\\u0001d\\u001fe\\u007ff\\b\\f\\r//\\\"\\\\\"}\n", 0), keys: (b"x\n", 0) },
    Case { name: "more escapes", input: b"{\"x\":\"\\u0000\\u000b\\u001b\\u0080\\u2028\\uffff\"}\n", x: (b"\x00\x0b\x1b\xc2\x80\xe2\x80\xa8\xef\xbf\xbf\n", 0), interp: (b"\x00\x0b\x1b\xc2\x80\xe2\x80\xa8\xef\xbf\xbf\n", 0), compact: (b"{\"x\":\"\\u0000\\u000b\\u001b\xc2\x80\xe2\x80\xa8\xef\xbf\xbf\"}\n", 0), keys: (b"x\n", 0) },
    Case { name: "raw DEL is accepted", input: b"{\"x\":\"a\x7fb\"}\n", x: (b"a\x7fb\n", 0), interp: (b"a\x7fb\n", 0), compact: (b"{\"x\":\"a\\u007fb\"}\n", 0), keys: (b"x\n", 0) },
    Case { name: "raw tab is refused", input: b"{\"x\":\"a\x09b\"}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "raw 0x1f is refused", input: b"{\"x\":\"a\x1fb\"}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "escaped NUL", input: b"{\"x\":\"a\\u0000b\"}\n", x: (b"a\x00b\n", 0), interp: (b"a\x00b\n", 0), compact: (b"{\"x\":\"a\\u0000b\"}\n", 0), keys: (b"x\n", 0) },
    Case { name: "raw NUL in a string", input: b"{\"x\":\"a\x00b\"}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "lone high surrogate", input: b"{\"x\":\"a\\ud800b\"}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "lone low surrogate", input: b"{\"x\":\"a\\udc00b\"}\n", x: (b"a\xef\xbf\xbdb\n", 0), interp: (b"a\xef\xbf\xbdb\n", 0), compact: (b"{\"x\":\"a\xef\xbf\xbdb\"}\n", 0), keys: (b"x\n", 0) },
    Case { name: "uppercase hex escape", input: b"{\"x\":\"\\u00E9\"}\n", x: (b"\xc3\xa9\n", 0), interp: (b"\xc3\xa9\n", 0), compact: (b"{\"x\":\"\xc3\xa9\"}\n", 0), keys: (b"x\n", 0) },
    Case { name: "bad escape", input: b"{\"x\":\"\\q\"}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "invalid UTF-8: ff", input: b"{\"x\":\"a\xffb\"}\n", x: (b"a\xef\xbf\xbdb\n", 0), interp: (b"a\xef\xbf\xbdb\n", 0), compact: (b"{\"x\":\"a\xef\xbf\xbdb\"}\n", 0), keys: (b"x\n", 0) },
    Case { name: "invalid UTF-8: truncated pair", input: b"{\"x\":\"a\xc3b\"}\n", x: (b"a\xef\xbf\xbdb\n", 0), interp: (b"a\xef\xbf\xbdb\n", 0), compact: (b"{\"x\":\"a\xef\xbf\xbdb\"}\n", 0), keys: (b"x\n", 0) },
    Case { name: "invalid UTF-8: truncated pair at end", input: b"{\"x\":\"a\xc3\"}\n", x: (b"a\xef\xbf\xbd\n", 0), interp: (b"a\xef\xbf\xbd\n", 0), compact: (b"{\"x\":\"a\xef\xbf\xbd\"}\n", 0), keys: (b"x\n", 0) },
    Case { name: "invalid UTF-8: truncated quad swallows the tail", input: b"{\"x\":\"a\xf0ab\"}\n", x: (b"a\xef\xbf\xbd\n", 0), interp: (b"a\xef\xbf\xbd\n", 0), compact: (b"{\"x\":\"a\xef\xbf\xbd\"}\n", 0), keys: (b"x\n", 0) },
    Case { name: "invalid UTF-8: truncated triple", input: b"{\"x\":\"a\xe2\x82b\"}\n", x: (b"a\xef\xbf\xbdb\n", 0), interp: (b"a\xef\xbf\xbdb\n", 0), compact: (b"{\"x\":\"a\xef\xbf\xbdb\"}\n", 0), keys: (b"x\n", 0) },
    Case { name: "invalid UTF-8: overlong", input: b"{\"x\":\"a\xc0\xafb\"}\n", x: (b"a\xef\xbf\xbd\xef\xbf\xbdb\n", 0), interp: (b"a\xef\xbf\xbd\xef\xbf\xbdb\n", 0), compact: (b"{\"x\":\"a\xef\xbf\xbd\xef\xbf\xbdb\"}\n", 0), keys: (b"x\n", 0) },
    Case { name: "invalid UTF-8: encoded surrogate", input: b"{\"x\":\"a\xed\xa0\x80b\"}\n", x: (b"a\xef\xbf\xbdb\n", 0), interp: (b"a\xef\xbf\xbdb\n", 0), compact: (b"{\"x\":\"a\xef\xbf\xbdb\"}\n", 0), keys: (b"x\n", 0) },
    Case { name: "invalid UTF-8: above U+10FFFF", input: b"{\"x\":\"a\xf4\x90\x80\x80b\"}\n", x: (b"a\xef\xbf\xbdb\n", 0), interp: (b"a\xef\xbf\xbdb\n", 0), compact: (b"{\"x\":\"a\xef\xbf\xbdb\"}\n", 0), keys: (b"x\n", 0) },
    Case { name: "invalid UTF-8: f8", input: b"{\"x\":\"a\xf8\x88\x80\x80\x80b\"}\n", x: (b"a\xef\xbf\xbd\xef\xbf\xbd\xef\xbf\xbd\xef\xbf\xbd\xef\xbf\xbdb\n", 0), interp: (b"a\xef\xbf\xbd\xef\xbf\xbd\xef\xbf\xbd\xef\xbf\xbd\xef\xbf\xbdb\n", 0), compact: (b"{\"x\":\"a\xef\xbf\xbd\xef\xbf\xbd\xef\xbf\xbd\xef\xbf\xbd\xef\xbf\xbdb\"}\n", 0), keys: (b"x\n", 0) },
    Case { name: "invalid UTF-8: stray continuations", input: b"{\"x\":\"a\x80\x80b\"}\n", x: (b"a\xef\xbf\xbd\xef\xbf\xbdb\n", 0), interp: (b"a\xef\xbf\xbd\xef\xbf\xbdb\n", 0), compact: (b"{\"x\":\"a\xef\xbf\xbd\xef\xbf\xbdb\"}\n", 0), keys: (b"x\n", 0) },
    Case { name: "invalid UTF-8 checked after escapes", input: b"{\"x\":\"\xc3\\u00a9\"}\n", x: (b"\xef\xbf\xbd\xc2\xa9\n", 0), interp: (b"\xef\xbf\xbd\xc2\xa9\n", 0), compact: (b"{\"x\":\"\xef\xbf\xbd\xc2\xa9\"}\n", 0), keys: (b"x\n", 0) },
    Case { name: "invalid UTF-8 in a key", input: b"{\"\xffk\":1}\n", x: (b"null\n", 0), interp: (b"null\n", 0), compact: (b"{\"\xef\xbf\xbdk\":1}\n", 0), keys: (b"\xef\xbf\xbdk\n", 0) },
    Case { name: "invalid byte after a document", input: b"{\"x\":1}\xff\n", x: (b"1\n", 5), interp: (b"1\n", 5), compact: (b"{\"x\":1}\n", 5), keys: (b"x\n", 5) },
    Case { name: "BOM", input: b"\xef\xbb\xbf{\"x\":1}\n", x: (b"1\n", 0), interp: (b"1\n", 0), compact: (b"{\"x\":1}\n", 0), keys: (b"x\n", 0) },
    Case { name: "malformed BOM", input: b"\xef\xbb{\"x\":1}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "BOM prefix only", input: b"\xef", x: (b"", 0), interp: (b"", 0), compact: (b"", 0), keys: (b"", 0) },
    Case { name: "BOM after a document", input: b"{\"x\":1}\xef\xbb\xbf{\"x\":2}\n", x: (b"1\n", 5), interp: (b"1\n", 5), compact: (b"{\"x\":1}\n", 5), keys: (b"x\n", 5) },
    Case { name: "nested pretty output", input: b"{\"x\":{\"a\":[1,{\"b\":null},[]],\"c\":{},\"d\":\"s\",\"e\":true}}\n", x: (b"{\n  \"a\": [\n    1,\n    {\n      \"b\": null\n    },\n    []\n  ],\n  \"c\": {},\n  \"d\": \"s\",\n  \"e\": true\n}\n", 0), interp: (b"{\"a\":[1,{\"b\":null},[]],\"c\":{},\"d\":\"s\",\"e\":true}\n", 0), compact: (b"{\"x\":{\"a\":[1,{\"b\":null},[]],\"c\":{},\"d\":\"s\",\"e\":true}}\n", 0), keys: (b"x\n", 0) },
    Case { name: "array value", input: b"{\"x\":[1,\"two\",false]}\n", x: (b"[\n  1,\n  \"two\",\n  false\n]\n", 0), interp: (b"[1,\"two\",false]\n", 0), compact: (b"{\"x\":[1,\"two\",false]}\n", 0), keys: (b"x\n", 0) },
    Case { name: "false", input: b"{\"x\":false}\n", x: (b"false\n", 0), interp: (b"false\n", 0), compact: (b"{\"x\":false}\n", 0), keys: (b"x\n", 0) },
    Case { name: "two glued documents", input: b"{\"x\":1}{\"x\":2}\n", x: (b"1\n2\n", 0), interp: (b"1\n2\n", 0), compact: (b"{\"x\":1}\n{\"x\":2}\n", 0), keys: (b"x\nx\n", 0) },
    Case { name: "two documents", input: b"{\"x\":1}\n{\"x\":2}\n", x: (b"1\n2\n", 0), interp: (b"1\n2\n", 0), compact: (b"{\"x\":1}\n{\"x\":2}\n", 0), keys: (b"x\nx\n", 0) },
    Case { name: "CRLF", input: b"{\"x\":1}\x0d\n{\"x\":2}\x0d\n", x: (b"1\n2\n", 0), interp: (b"1\n2\n", 0), compact: (b"{\"x\":1}\n{\"x\":2}\n", 0), keys: (b"x\nx\n", 0) },
    Case { name: "document then garbage", input: b"{\"x\":1}\ngarbage\n", x: (b"1\n", 5), interp: (b"1\n", 5), compact: (b"{\"x\":1}\n", 5), keys: (b"x\n", 5) },
    Case { name: "document glued to garbage", input: b"{\"x\":1}garbage", x: (b"1\n", 5), interp: (b"1\n", 5), compact: (b"{\"x\":1}\n", 5), keys: (b"x\n", 5) },
    Case { name: "document then number", input: b"{\"x\":1}2\n", x: (b"1\n", 5), interp: (b"1\n", 5), compact: (b"{\"x\":1}\n2\n", 0), keys: (b"x\n", 5) },
    Case { name: "number then document", input: b"1{\"x\":2}\n", x: (b"2\n", 0), interp: (b"2\n", 0), compact: (b"1\n{\"x\":2}\n", 0), keys: (b"x\n", 0) },
    Case { name: "literal before an error is lost", input: b"{\"x\":1} 5]\n", x: (b"1\n", 5), interp: (b"1\n", 5), compact: (b"{\"x\":1}\n", 5), keys: (b"x\n", 5) },
    Case { name: "true before an error is lost", input: b"{\"x\":1} true,\n", x: (b"1\n", 5), interp: (b"1\n", 5), compact: (b"{\"x\":1}\n", 5), keys: (b"x\n", 5) },
    Case { name: "glued strings", input: b"\"a\"\"b\"\n", x: (b"", 5), interp: (b"", 5), compact: (b"\"a\"\n\"b\"\n", 0), keys: (b"", 5) },
    Case { name: "truefalse", input: b"truefalse\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "true false", input: b"true false\n", x: (b"", 5), interp: (b"", 5), compact: (b"true\nfalse\n", 0), keys: (b"", 5) },
    Case { name: "null", input: b"null\n", x: (b"null\n", 0), interp: (b"null\n", 0), compact: (b"null\n", 0), keys: (b"", 5) },
    Case { name: "array", input: b"[1,2]\n", x: (b"", 5), interp: (b"", 5), compact: (b"[1,2]\n", 0), keys: (b"0\n1\n", 0) },
    Case { name: "whitespace only", input: b" \n\x09\x0d\n", x: (b"", 0), interp: (b"", 0), compact: (b"", 0), keys: (b"", 0) },
    Case { name: "empty", input: b"", x: (b"", 0), interp: (b"", 0), compact: (b"", 0), keys: (b"", 0) },
    Case { name: "lone quote", input: b"\"", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "lone quote, newline", input: b"\"\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "truncated object", input: b"{\"x\":1}{\"x\":", x: (b"1\n", 5), interp: (b"1\n", 5), compact: (b"{\"x\":1}\n", 5), keys: (b"x\n", 5) },
    Case { name: "truncated object, newline", input: b"{\"x\":1}\n{\"x\":\n", x: (b"1\n", 5), interp: (b"1\n", 5), compact: (b"{\"x\":1}\n", 5), keys: (b"x\n", 5) },
    Case { name: "unmatched close", input: b"[1]]\n", x: (b"", 5), interp: (b"", 5), compact: (b"[1]\n", 5), keys: (b"0\n", 5) },
    Case { name: "trailing comma", input: b"{\"x\":[1,]}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "non-string key", input: b"{1:2}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "missing colon", input: b"{\"x\" 1}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "single quotes", input: b"{'x':1}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "form feed is not whitespace", input: b"\x0c{\"x\":1}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "NUL between documents", input: b"{\"x\":1}\x00{\"x\":2}\n", x: (b"1\n", 5), interp: (b"1\n", 5), compact: (b"{\"x\":1}\n", 5), keys: (b"x\n", 5) },
    Case { name: "NUL inside a number token", input: b"{\"x\":1} 12\x0034", x: (b"1\n", 5), interp: (b"1\n", 5), compact: (b"{\"x\":1}\n12\n", 0), keys: (b"x\n", 5) },
    Case { name: "NUL inside true", input: b"tr\x00ue\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "RS is an ordinary byte", input: b"{\"x\":1}\x1e{\"x\":2}\n", x: (b"1\n", 5), interp: (b"1\n", 5), compact: (b"{\"x\":1}\n", 5), keys: (b"x\n", 5) },
    Case { name: "comment", input: b"# c\n{\"x\":1}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "depth 256", input: b"[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]\n", x: (b"", 5), interp: (b"", 5), compact: (b"[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]\n", 0), keys: (b"0\n", 0) },
    Case { name: "depth 257", input: b"[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
    Case { name: "object depth 128", input: b"{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":1}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}\n", x: (b"null\n", 0), interp: (b"null\n", 0), compact: (b"{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":1}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}\n", 0), keys: (b"a\n", 0) },
    Case { name: "object depth 129", input: b"{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":{\"a\":1}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}}\n", x: (b"", 5), interp: (b"", 5), compact: (b"", 5), keys: (b"", 5) },
];

fn raw() -> Opts {
    Opts {
        raw: true,
        ..Opts::default()
    }
}

fn x_or_null(doc: &Value) -> Result<&Value, Error> {
    Ok(jq::get(doc, "x")?.unwrap_or(&Value::Null))
}

/// `jq -r '.x'`
fn dot_x(bytes: &[u8]) -> Run {
    jq::run(bytes, raw(), |doc, out| {
        out.value(x_or_null(doc)?);
        Ok(())
    })
}

/// `jq -r '"\(.x)"'`
fn interp_x(bytes: &[u8]) -> Run {
    jq::run(bytes, raw(), |doc, out| {
        out.string(&jq::interp(x_or_null(doc)?));
        Ok(())
    })
}

/// `jq -c .`: a compact text has the bytes and the status of the `-c`
/// output (no `-e`, so a `null` output is exit 0 either way).
fn compact_doc(bytes: &[u8]) -> Run {
    jq::run(bytes, raw(), |doc, out| {
        out.string(&jq::compact(doc));
        Ok(())
    })
}

/// `jq -r 'to_entries[]|.key'`
fn entry_keys(bytes: &[u8]) -> Run {
    jq::run(bytes, raw(), |doc, out| {
        for (key, _) in jq::to_entries(doc)? {
            out.value(&key);
        }
        Ok(())
    })
}

/// `jq -sc .`
fn slurp_compact(bytes: &[u8]) -> Run {
    let opts = Opts {
        slurp: true,
        ..raw()
    };
    jq::run(bytes, opts, |doc, out| {
        out.string(&jq::compact(doc));
        Ok(())
    })
}

fn show(b: &[u8]) -> String {
    format!("{:?}", String::from_utf8_lossy(b))
}

fn check(name: &str, prog: &str, got: Run, want: (&[u8], i32)) -> Option<String> {
    (got.stdout != want.0 || got.status != want.1).then(|| {
        format!(
            "{name} / {prog}: got {} rc={}, want {} rc={}",
            show(&got.stdout),
            got.status,
            show(want.0),
            want.1
        )
    })
}

#[test]
fn jq_unit() {
    let mut bad = Vec::new();
    for c in CASES {
        bad.extend(check(c.name, "-r .x", dot_x(c.input), c.x));
        bad.extend(check(c.name, "interp", interp_x(c.input), c.interp));
        bad.extend(check(c.name, "-c .", compact_doc(c.input), c.compact));
        bad.extend(check(c.name, "keys", entry_keys(c.input), c.keys));
    }
    assert!(
        bad.is_empty(),
        "{} mismatches:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

fn compacts(values: &[Value]) -> Vec<String> {
    values.iter().map(jq::compact).collect()
}

#[test]
fn stream_and_tail() {
    let (v, bad) = jq::stream(b"{\"a\":1}\n{\"b\":[2]}\n");
    assert_eq!(
        (compacts(&v), bad),
        (vec!["{\"a\":1}".into(), "{\"b\":[2]}".into()], false)
    );

    // jq prints the outputs before the parse error.
    let (v, bad) = jq::stream(b"{\"a\":1}\nnot json\n{\"b\":2}\n");
    assert_eq!((compacts(&v), bad), (vec!["{\"a\":1}".into()], true));

    assert_eq!(jq::stream(b" \n\t\r\n"), (vec![], false));
    assert_eq!(jq::stream(b""), (vec![], false));
    assert_eq!(jq::stream(b"\""), (vec![], true));

    // A truncated last line keeps the complete lines before it.
    let (v, bad) = jq::stream(b"{\"type\":\"a\"}\n{\"type\":\"b\"}\n{\"type\":");
    assert_eq!((v.len(), bad), (2, true));
}

#[test]
fn slurp_all_or_nothing() {
    let v = jq::slurp(b"{\"a\":1}{\"b\":2}\n3").expect("valid stream");
    assert_eq!(compacts(&v), ["{\"a\":1}", "{\"b\":2}", "3"]);
    assert_eq!(jq::slurp(b"{\"a\":1}\nnot json\n"), None);
    assert_eq!(jq::slurp(b"{\"a\":1}\n{\"b\":"), None);
    assert_eq!(jq::slurp(b""), Some(vec![]));
    assert_eq!(jq::slurp(b" \n"), Some(vec![]));

    let r = slurp_compact(b"{\"a\":1}\nnot json\n");
    assert_eq!((r.stdout, r.status), (vec![], 5));
    let r = slurp_compact(b"");
    assert_eq!((r.stdout, r.status), (b"[]\n".to_vec(), 0));
}

/// The `-e` status rules (jq 1.7.1 `main.c`): the last document decides,
/// an error is 5, no output at all is 4, a `false`/`null` last output is 1.
#[test]
fn exit_status_rules() {
    let e = Opts {
        exit_status: true,
        ..Opts::default()
    };
    let dot_xe = |b: &[u8]| {
        let r = jq::run(b, e, |doc, out| {
            out.value(x_or_null(doc)?);
            Ok(())
        });
        r.status
    };
    assert_eq!(dot_xe(b"1 {\"x\":true}\n"), 0, "an error, then true");
    assert_eq!(dot_xe(b"{\"x\":true} 1\n"), 5, "true, then an error");
    assert_eq!(dot_xe(b"{\"x\":true} {\"x\":false}\n"), 1);
    assert_eq!(dot_xe(b"{\"x\":null}\n"), 1);
    assert_eq!(dot_xe(b""), 4);
    assert_eq!(dot_xe(b"{\"x\":1} garbage\n"), 5);
    // Without -e, only an error in the last document, or a parse error.
    assert_eq!(dot_x(b"1 {\"x\":2}\n").status, 0);
    assert_eq!(dot_x(b"{\"x\":2} 1\n").status, 5);
}

// ── differential against jq 1.7.1 ──────────────────────────────────────────

type Compose = fn(&[u8]) -> Run;

struct Prog {
    /// Provider file the program is quoted from, or "" for a probe.
    file: &'static str,
    flags: &'static str,
    text: &'static str,
    rust: Compose,
}

fn opts(flags: &str) -> Opts {
    Opts {
        slurp: flags.contains('s'),
        raw: flags.contains('r'),
        exit_status: flags.contains('e'),
    }
}

fn is_str(v: Option<&Value>, s: &str) -> bool {
    matches!(v, Some(Value::String(t)) if t == s)
}

/// `.p // "n/a"` inside an interpolation.
fn cell(v: &Value, paths: &[&[&str]]) -> Result<String, Error> {
    Ok(jq::first_truthy(v, paths)?.map_or_else(|| "n/a".to_owned(), jq::interp))
}

/// `jq -r '.FIELD // empty'`
fn field_or_empty(bytes: &[u8], field: &str) -> Run {
    jq::run(bytes, raw(), |doc, out| {
        if let Some(v) = jq::first_truthy(doc, &[&[field]])? {
            out.value(v);
        }
        Ok(())
    })
}

/// `jq -r '.A // .B // … // "DEFAULT"'`
fn fields_or(bytes: &[u8], fields: &[&[&str]], default: &str) -> Run {
    jq::run(bytes, raw(), |doc, out| {
        match jq::first_truthy(doc, fields)? {
            Some(v) => out.value(v),
            None => out.string(default),
        }
        Ok(())
    })
}

fn usage_check(bytes: &[u8]) -> Run {
    jq::run(bytes, opts("e"), |doc, out| {
        if let Some(m) = jq::first_truthy(doc, &[&["modelUsage"]])? {
            out.value(&Value::Bool(jq::length(m)? > 0.0));
        }
        Ok(())
    })
}

/// The `.modelUsage | to_entries[] | "| \(.key) | …"` rows; `cols` are the
/// `//` pairs between the key and the cost.
fn usage_rows(bytes: &[u8], cols: &[[&str; 2]]) -> Run {
    jq::run(bytes, raw(), |doc, out| {
        let usage = jq::get(doc, "modelUsage")?.unwrap_or(&Value::Null);
        for (key, value) in jq::to_entries(usage)? {
            let mut row = format!("| {} |", jq::interp(&key));
            for [a, b] in cols {
                row += &format!(" {} |", cell(value, &[&[a], &[b]])?);
            }
            row += &format!(" ${} |", cell(value, &[&["costUSD"], &["cost_usd"]])?);
            out.string(&row);
        }
        Ok(())
    })
}

const CLAUDE_COLS: &[[&str; 2]] = &[
    ["inputTokens", "input_tokens"],
    ["outputTokens", "output_tokens"],
    ["cacheReadInputTokens", "cache_read_input_tokens"],
    ["cacheCreationInputTokens", "cache_creation_input_tokens"],
];

const GROK_COLS: &[[&str; 2]] = &[
    ["inputTokens", "input_tokens"],
    ["outputTokens", "output_tokens"],
    ["cacheReadInputTokens", "cache_read_input_tokens"],
];

/// `jq -e '.sessionId // .session_id'`: the last alternative is output as
/// it is, falsy or not.
fn session_check(bytes: &[u8]) -> Run {
    jq::run(bytes, opts("e"), |doc, out| {
        match jq::first_truthy(doc, &[&["sessionId"]])? {
            Some(v) => out.value(v),
            None => out.value(jq::get(doc, "session_id")?.unwrap_or(&Value::Null)),
        }
        Ok(())
    })
}

fn array(doc: &Value) -> &[Value] {
    match doc {
        Value::Array(a) => a,
        _ => unreachable!("-s gives an array"),
    }
}

fn codex_text(bytes: &[u8]) -> Run {
    jq::run(bytes, opts("sr"), |doc, out| {
        let mut text = Value::String(String::new());
        let mut complete = false;
        for e in array(doc) {
            let ty = jq::get(e, "type")?;
            if is_str(ty, "turn.started") {
                text = Value::String(String::new());
                complete = false;
            } else if is_str(ty, "item.completed")
                && is_str(jq::path(e, &["item", "type"])?, "agent_message")
            {
                text = jq::first_truthy(e, &[&["item", "text"]])?
                    .cloned()
                    .unwrap_or_else(|| Value::String(String::new()));
            } else if is_str(ty, "turn.completed") {
                complete = true;
            } else if is_str(ty, "turn.failed") {
                complete = false;
            }
        }
        if let (true, Value::String(s)) = (complete, &text) {
            out.string(s);
        }
        Ok(())
    })
}

fn codex_usage(bytes: &[u8]) -> Run {
    jq::run(bytes, opts("sr"), |doc, out| {
        let mut last = None;
        for e in array(doc) {
            if is_str(jq::get(e, "type")?, "turn.completed") {
                last = Some(jq::get(e, "usage")?.unwrap_or(&Value::Null));
            }
        }
        let empty = Value::Object(Default::default());
        let u = last.filter(|v| jq::truthy(Some(v))).unwrap_or(&empty);
        out.string(&format!(
            "| (not reported) | {} | {} | {} |",
            cell(u, &[&["input_tokens"]])?,
            cell(u, &[&["output_tokens"]])?,
            cell(u, &[&["cached_input_tokens"]])?
        ));
        Ok(())
    })
}

fn codex_events_check(bytes: &[u8]) -> Run {
    jq::run(bytes, opts("se"), |doc, out| {
        let a = array(doc);
        let all = a
            .iter()
            .all(|e| matches!(e, Value::Object(o) if o.contains_key("type")));
        out.value(&Value::Bool(!a.is_empty() && all));
        Ok(())
    })
}

fn codex_errors(bytes: &[u8]) -> Run {
    jq::run(bytes, opts("sr"), |doc, out| {
        for e in array(doc) {
            let ty = jq::get(e, "type")?;
            let msg = if is_str(ty, "error") {
                jq::get(e, "message")?
            } else if is_str(ty, "turn.failed") {
                jq::path(e, &["error", "message"])?
            } else {
                None
            };
            if let Some(Value::String(s)) = msg {
                out.string(s);
            }
        }
        Ok(())
    })
}

const CLAUDE_ROWS: &str = r#"
                .modelUsage | to_entries[] |
                "| \(.key) | \(.value.inputTokens // .value.input_tokens // "n/a") | \(.value.outputTokens // .value.output_tokens // "n/a") | \(.value.cacheReadInputTokens // .value.cache_read_input_tokens // "n/a") | \(.value.cacheCreationInputTokens // .value.cache_creation_input_tokens // "n/a") | $\(.value.costUSD // .value.cost_usd // "n/a") |"
            "#;

const GROK_ROWS: &str = r#"
                .modelUsage | to_entries[] |
                "| \(.key) | \(.value.inputTokens // .value.input_tokens // "n/a") | \(.value.outputTokens // .value.output_tokens // "n/a") | \(.value.cacheReadInputTokens // .value.cache_read_input_tokens // "n/a") | $\(.value.costUSD // .value.cost_usd // "n/a") |"
            "#;

const CODEX_TEXT: &str = r#"
        reduce .[] as $e ({text: "", complete: false};
            if $e.type == "turn.started" then {text: "", complete: false}
            elif $e.type == "item.completed" and $e.item.type == "agent_message"
                then .text = ($e.item.text // "")
            elif $e.type == "turn.completed" then .complete = true
            elif $e.type == "turn.failed" then .complete = false
            else . end)
        | select(.complete) | .text | select(type == "string")
    "#;

const CODEX_USAGE: &str = r#"
        [.[] | select(.type == "turn.completed") | .usage] | last // {}
        | "| (not reported) | \(.input_tokens // "n/a") | \(.output_tokens // "n/a") | \(.cached_input_tokens // "n/a") |"
    "#;

const CODEX_ERRORS: &str = r#".[] | if .type == "error" then .message
            elif .type == "turn.failed" then .error.message
            else empty end | strings"#;

/// Every `jq FLAGS 'PROGRAM'` of the three provider files, in file order,
/// then the probes.
const PROGS: &[Prog] = &[
    Prog {
        file: "claude.sh",
        flags: "r",
        text: ".result // empty",
        rust: |b| field_or_empty(b, "result"),
    },
    Prog {
        file: "claude.sh",
        flags: "e",
        text: "(.modelUsage // empty) | length > 0",
        rust: usage_check,
    },
    Prog {
        file: "claude.sh",
        flags: "r",
        text: CLAUDE_ROWS,
        rust: |b| usage_rows(b, CLAUDE_COLS),
    },
    Prog {
        file: "claude.sh",
        flags: "r",
        text: r#".total_cost_usd // "n/a""#,
        rust: |b| fields_or(b, &[&["total_cost_usd"]], "n/a"),
    },
    Prog {
        file: "claude.sh",
        flags: "r",
        text: r#".num_turns // "n/a""#,
        rust: |b| fields_or(b, &[&["num_turns"]], "n/a"),
    },
    Prog {
        file: "claude.sh",
        flags: "r",
        text: r#".result // """#,
        rust: |b| fields_or(b, &[&["result"]], ""),
    },
    Prog {
        file: "grok.sh",
        flags: "r",
        text: ".text // empty",
        rust: |b| field_or_empty(b, "text"),
    },
    Prog {
        file: "grok.sh",
        flags: "e",
        text: "(.modelUsage // empty) | length > 0",
        rust: usage_check,
    },
    Prog {
        file: "grok.sh",
        flags: "r",
        text: GROK_ROWS,
        rust: |b| usage_rows(b, GROK_COLS),
    },
    Prog {
        file: "grok.sh",
        flags: "r",
        text: r#".total_cost_usd // .totalCostUSD // "n/a""#,
        rust: |b| fields_or(b, &[&["total_cost_usd"], &["totalCostUSD"]], "n/a"),
    },
    Prog {
        file: "grok.sh",
        flags: "e",
        text: ".sessionId // .session_id",
        rust: session_check,
    },
    Prog {
        file: "grok.sh",
        flags: "r",
        text: r#".sessionId // .session_id // "n/a""#,
        rust: |b| fields_or(b, &[&["sessionId"], &["session_id"]], "n/a"),
    },
    Prog {
        file: "grok.sh",
        flags: "r",
        text: r#".result // """#,
        rust: |b| fields_or(b, &[&["result"]], ""),
    },
    Prog {
        file: "codex.sh",
        flags: "sr",
        text: CODEX_TEXT,
        rust: codex_text,
    },
    Prog {
        file: "codex.sh",
        flags: "sr",
        text: CODEX_USAGE,
        rust: codex_usage,
    },
    Prog {
        file: "codex.sh",
        flags: "se",
        text: r#"length > 0 and all(.[]; type == "object" and has("type"))"#,
        rust: codex_events_check,
    },
    Prog {
        file: "codex.sh",
        flags: "sr",
        text: CODEX_ERRORS,
        rust: codex_errors,
    },
    Prog {
        file: "",
        flags: "r",
        text: ".x",
        rust: dot_x,
    },
    Prog {
        file: "",
        flags: "r",
        text: r#""\(.x)""#,
        rust: interp_x,
    },
    Prog {
        file: "",
        flags: "c",
        text: ".",
        rust: compact_doc,
    },
    Prog {
        file: "",
        flags: "r",
        text: "to_entries[]|.key",
        rust: entry_keys,
    },
    Prog {
        file: "",
        flags: "sc",
        text: ".",
        rust: slurp_compact,
    },
];

fn reference(file: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../reference/ai-utils")
        .join(file)
}

/// The programs above are the provider files' programs, all of them, in
/// order: a program edited upstream fails here instead of comparing a stale
/// composition.
fn assert_programs_are_verbatim() {
    let quoted = regex::Regex::new(r"jq (-[a-z]+) '([^']*)'").unwrap();
    for file in ["claude.sh", "grok.sh", "codex.sh"] {
        let src = std::fs::read_to_string(reference(&format!("providers/{file}"))).unwrap();
        let found: Vec<(String, String)> = quoted
            .captures_iter(&src)
            .map(|c| (c[1][1..].to_owned(), c[2].to_owned()))
            .collect();
        let ours: Vec<(String, String)> = PROGS
            .iter()
            .filter(|p| p.file == file)
            .map(|p| (p.flags.to_owned(), p.text.to_owned()))
            .collect();
        assert_eq!(found, ours, "{file}: jq programs changed");
    }
}

/// The real jq: stdout and exit status (stderr dropped, as every provider
/// call does with `2>/dev/null` or `>/dev/null 2>&1`).
fn real_jq(flags: &str, text: &str, file: &Path) -> (Vec<u8>, i32) {
    let out = Command::new("jq")
        .arg(format!("-{flags}"))
        .arg(text)
        .arg(file)
        .output()
        .expect("run jq");
    (
        out.stdout,
        out.status.code().expect("jq exited by a signal"),
    )
}

fn line(s: &str) -> Vec<u8> {
    format!("{s}\n").into_bytes()
}

/// Inputs: the reference fixtures, every `jq_unit` input, the Review Focus
/// capture shapes, and prefix sweeps of a small claude document and of a
/// codex stream.
fn corpus() -> Vec<(String, Vec<u8>)> {
    let mut c: Vec<(String, Vec<u8>)> = Vec::new();
    let fixtures = reference("tests/fixtures");
    let mut names: Vec<_> = std::fs::read_dir(&fixtures)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    for n in names {
        let bytes = std::fs::read(fixtures.join(&n)).unwrap();
        c.push((format!("fixture {n}"), bytes));
    }
    for k in CASES {
        c.push((format!("case {}", k.name), k.input.to_vec()));
    }

    let mut add = |name: &str, bytes: Vec<u8>| c.push((name.to_owned(), bytes));
    let doc = |usage: &str| {
        line(&format!(
            r#"{{"type":"result","result":"done","total_cost_usd":0.25,"num_turns":3,"sessionId":"s-1","modelUsage":{usage}}}"#
        ))
    };
    for (name, usage) in [
        ("empty object", "{}"),
        ("empty array", "[]"),
        (
            "array of entries",
            r#"[{"inputTokens":1},{"input_tokens":2}]"#,
        ),
        ("string", r#""abc""#),
        ("empty string", r#""""#),
        ("number", "5"),
        ("negative number", "-3"),
        ("zero", "0"),
        ("true", "true"),
        ("false", "false"),
        ("null", "null"),
        ("nan", "nan"),
        ("tiny number", "1e-400"),
        ("huge number", "1E400"),
        ("number below Etiny", "1e-9999999999"),
        ("infinite number", "1e9999999999"),
        ("minus zero", "-0"),
        ("zero with digits", "0.000"),
        ("entry is a string", r#"{"m":"str"}"#),
        ("entry is a number", r#"{"m":5}"#),
        ("entry is null", r#"{"m":null}"#),
        ("entry is true", r#"{"m":true}"#),
        ("entry is empty", r#"{"m":{}}"#),
        (
            "second entry is a string",
            r#"{"a":{"inputTokens":1},"b":"x","c":{"inputTokens":3}}"#,
        ),
        (
            "false falls through",
            r#"{"m":{"inputTokens":false,"input_tokens":7,"costUSD":false}}"#,
        ),
        ("zero is kept", r#"{"m":{"inputTokens":0,"costUSD":0}}"#),
        (
            "number spellings",
            r#"{"m":{"inputTokens":1E3,"outputTokens":0.10,"cacheReadInputTokens":-0,"costUSD":1e-7}}"#,
        ),
        (
            "nested values",
            r#"{"m":{"inputTokens":{"a":[1,"b"]},"outputTokens":[],"costUSD":"1.5"}}"#,
        ),
        (
            "duplicate entries",
            r#"{"b":{"inputTokens":1},"a":{"inputTokens":2},"b":{"inputTokens":3}}"#,
        ),
        (
            "ten entries",
            r#"{"k9":{},"k1":{},"k8":{},"k2":{},"k7":{},"k3":{},"k6":{},"k4":{},"k5":{},"k0":{}}"#,
        ),
        (
            "odd model names",
            r#"{"m\nx":{},"":{},"\u0000z":{},"caf\u00e9":{},"a\"b":{}}"#,
        ),
        (
            "snake and camel",
            r#"{"c":{"inputTokens":1,"outputTokens":2,"cacheReadInputTokens":3,"cacheCreationInputTokens":4,"costUSD":0.5},"s":{"input_tokens":5,"output_tokens":6,"cache_read_input_tokens":7,"cache_creation_input_tokens":8,"cost_usd":0.25}}"#,
        ),
    ] {
        add(&format!("modelUsage {name}"), doc(usage));
    }
    for (name, v) in [
        ("string with trailing newlines", r#""a\n\n""#),
        ("newline only", r#""\n""#),
        ("empty", r#""""#),
        ("null", "null"),
        ("false", "false"),
        ("true", "true"),
        ("zero", "0"),
        ("1.0", "1.0"),
        ("object", r#"{"a":1}"#),
        ("array", r#"[1,"a"]"#),
        ("nan", "nan"),
        ("NUL escape", r#""a\u0000b""#),
        ("escapes", r#""tab\there \"q\" back\\slash""#),
    ] {
        let fields = format!(
            r#""result":{v},"text":{v},"total_cost_usd":{v},"totalCostUSD":2,"num_turns":{v},"sessionId":{v},"session_id":{v}"#
        );
        add(&format!("fields {name}"), line(&format!("{{{fields}}}")));
    }
    add("no fields", line(r#"{"type":"result"}"#));
    add(
        "snake session only",
        line(r#"{"session_id":"s-2","totalCostUSD":0.5}"#),
    );
    add(
        "session false then snake",
        line(r#"{"sessionId":false,"session_id":false}"#),
    );
    add(
        "stderr dump",
        b"Error: request failed\nUnauthorized: HTTP 401\n".to_vec(),
    );
    add(
        "no trailing newline",
        br#"{"result":"x","modelUsage":{"m":{"inputTokens":1}}}"#.to_vec(),
    );
    add(
        "pretty, no trailing newline",
        b"{\n  \"result\": \"x\",\n  \"modelUsage\": {\n    \"m\": {}\n  }\n}".to_vec(),
    );
    add("CRLF pretty", b"{\r\n  \"result\": \"x\"\r\n}\r\n".to_vec());
    add("BOM", b"\xef\xbb\xbf{\"result\":\"x\"}\n".to_vec());
    add(
        "warning before JSON",
        b"Shell cwd was reset\n{\"result\":\"x\"}\n".to_vec(),
    );
    add("two documents", b"{\"result\":\"a\",\"modelUsage\":{\"m\":{}}}\n{\"result\":\"b\",\"modelUsage\":{\"n\":{}}}\n".to_vec());
    add(
        "non-object then document",
        b"[1]\n{\"result\":\"b\",\"modelUsage\":{\"n\":{}},\"sessionId\":\"s\"}\n".to_vec(),
    );
    add(
        "document then non-object",
        b"{\"result\":\"a\",\"modelUsage\":{\"m\":{}},\"sessionId\":\"s\"}\n\"x\"\n".to_vec(),
    );
    add(
        "document then null",
        b"{\"result\":\"a\",\"modelUsage\":{\"m\":{}}}\nnull\n".to_vec(),
    );
    add(
        "usage then no usage",
        b"{\"modelUsage\":{\"m\":{}}}\n{\"modelUsage\":null}\n".to_vec(),
    );
    add(
        "no usage then usage",
        b"{\"modelUsage\":null}\n{\"modelUsage\":{\"m\":{}}}\n".to_vec(),
    );
    add(
        "document then garbage",
        b"{\"result\":\"a\",\"modelUsage\":{\"m\":{}}}\ngarbage\n".to_vec(),
    );
    add("NUL bytes", b"{\"result\":\"a\"}\x00\x00\n".to_vec());
    add(
        "invalid UTF-8 in result",
        b"{\"result\":\"a\xff\xfeb\xc3\",\"text\":\"\xe2\x82\"}\n".to_vec(),
    );
    add("raw NUL in result", b"{\"result\":\"a\x00b\"}\n".to_vec());
    add(
        "lone surrogate in result",
        b"{\"result\":\"a\\udc00b\\ud83d\\ude00\"}\n".to_vec(),
    );

    let ev = |s: &str| s.to_owned();
    let started = ev(r#"{"type":"thread.started","thread_id":"t"}"#);
    let turn = ev(r#"{"type":"turn.started"}"#);
    let msg = |t: &str| {
        format!(
            r#"{{"type":"item.completed","item":{{"id":"i","type":"agent_message","text":{t}}}}}"#
        )
    };
    let cmd = ev(
        r#"{"type":"item.completed","item":{"type":"command_execution","command":"curl","aggregated_output":"HTTP 401 Unauthorized"}}"#,
    );
    let done = |u: &str| format!(r#"{{"type":"turn.completed","usage":{u}}}"#);
    let failed = |m: &str| format!(r#"{{"type":"turn.failed","error":{m}}}"#);
    let err = |m: &str| format!(r#"{{"type":"error","message":{m}}}"#);
    let usage = r#"{"input_tokens":120,"cached_input_tokens":80,"output_tokens":7}"#;
    let jsonl = |lines: &[String]| {
        lines
            .iter()
            .map(|l| format!("{l}\n"))
            .collect::<String>()
            .into_bytes()
    };
    let streams: Vec<(&str, Vec<String>)> = vec![
        (
            "completed",
            vec![
                started.clone(),
                turn.clone(),
                msg(r#""Done.""#),
                done(usage),
            ],
        ),
        (
            "two messages",
            vec![
                turn.clone(),
                msg(r#""first""#),
                cmd.clone(),
                msg(r#""second""#),
                done(usage),
            ],
        ),
        (
            "message, no completion",
            vec![turn.clone(), msg(r#""partial""#)],
        ),
        (
            "completed then new turn",
            vec![
                turn.clone(),
                msg(r#""a""#),
                done(usage),
                turn.clone(),
                msg(r#""b""#),
            ],
        ),
        (
            "failed",
            vec![
                turn.clone(),
                msg(r#""a""#),
                failed(r#"{"message":"401 Unauthorized"}"#),
            ],
        ),
        (
            "completed then failed",
            vec![
                turn.clone(),
                msg(r#""a""#),
                done(usage),
                failed(r#"{"message":"boom"}"#),
            ],
        ),
        (
            "error events",
            vec![
                err(r#""Reconnecting... 1/5""#),
                err(r#""unexpected status 401 Unauthorized""#),
                failed(r#"{"message":"stream error"}"#),
            ],
        ),
        (
            "error message not a string",
            vec![err("5"), err("null"), failed(r#"{"message":["x"]}"#)],
        ),
        ("failed error is a string", vec![failed(r#""plain""#)]),
        (
            "failed error is null",
            vec![failed("null"), err(r#""after""#)],
        ),
        ("text null", vec![turn.clone(), msg("null"), done(usage)]),
        ("text false", vec![turn.clone(), msg("false"), done(usage)]),
        ("text number", vec![turn.clone(), msg("42"), done(usage)]),
        (
            "text missing",
            vec![
                turn.clone(),
                ev(r#"{"type":"item.completed","item":{"type":"agent_message"}}"#),
                done(usage),
            ],
        ),
        (
            "item not an object",
            vec![
                turn.clone(),
                ev(r#"{"type":"item.completed","item":"x"}"#),
                done(usage),
            ],
        ),
        (
            "item of another type",
            vec![
                turn.clone(),
                ev(r#"{"type":"item.started","item":{"type":"agent_message","text":"x"}}"#),
                done(usage),
            ],
        ),
        (
            "usage missing",
            vec![
                turn.clone(),
                msg(r#""a""#),
                ev(r#"{"type":"turn.completed"}"#),
            ],
        ),
        ("usage false", vec![turn.clone(), done("false")]),
        ("usage string", vec![turn.clone(), done(r#""x""#)]),
        ("usage number", vec![turn.clone(), done("7")]),
        (
            "usage partial",
            vec![
                turn.clone(),
                done(r#"{"input_tokens":0,"output_tokens":null}"#),
            ],
        ),
        (
            "usage last wins",
            vec![done(r#"{"input_tokens":1}"#), done(r#"{"input_tokens":2}"#)],
        ),
        (
            "usage big numbers",
            vec![done(
                r#"{"input_tokens":100000000000000000001,"output_tokens":1e3,"cached_input_tokens":1.50}"#,
            )],
        ),
        (
            "event without type",
            vec![turn.clone(), ev(r#"{"item":{}}"#), done(usage)],
        ),
        ("type null", vec![ev(r#"{"type":null}"#), done(usage)]),
        (
            "non-object event",
            vec![turn.clone(), ev("[1]"), done(usage)],
        ),
        ("number event", vec![turn.clone(), ev("3"), done(usage)]),
        (
            "null event",
            vec![turn.clone(), ev("null"), msg(r#""a""#), done(usage)],
        ),
        ("empty object event", vec![ev("{}")]),
    ];
    for (name, lines) in &streams {
        add(&format!("codex {name}"), jsonl(lines));
    }
    let base = jsonl(&streams[0].1);
    add(
        "codex CRLF",
        String::from_utf8(base.clone())
            .unwrap()
            .replace('\n', "\r\n")
            .into_bytes(),
    );
    add(
        "codex blank lines",
        String::from_utf8(base.clone())
            .unwrap()
            .replace('\n', "\n\n")
            .into_bytes(),
    );
    let mut glued = base.clone();
    glued.retain(|&b| b != b'\n');
    add("codex glued", glued);
    let mut nul = base.clone();
    nul.extend_from_slice(b"\x00");
    add("codex trailing NUL", nul);
    add(
        "codex stderr",
        b"Reading prompt from stdin...\nERROR: unexpected status 401 Unauthorized\n".to_vec(),
    );

    // Every prefix: a codex stream with a truncated last line, a claude
    // document cut anywhere.
    let small = line(
        r#"{"type":"result","result":"ok\n","modelUsage":{"m":{"inputTokens":12,"costUSD":0.5}},"total_cost_usd":0.5,"sessionId":"s"}"#,
    );
    for n in 0..small.len() {
        add(&format!("claude prefix {n}"), small[..n].to_vec());
    }
    let stream = jsonl(&[
        turn.clone(),
        msg(r#""ok""#),
        done(r#"{"input_tokens":1,"output_tokens":2}"#),
    ]);
    for n in 0..stream.len() {
        add(&format!("codex prefix {n}"), stream[..n].to_vec());
    }
    c
}

#[test]
fn jq_matches_jq() {
    bashref_test!();
    let version = Command::new("jq")
        .arg("--version")
        .output()
        .expect("jq on PATH");
    let version = String::from_utf8_lossy(&version.stdout).trim().to_owned();
    // Debian's 1.7.1 prints `jq-1.7`; `scripts/test-linux` checks the
    // package version. macOS's jq 1.8 is not the oracle.
    assert!(
        version == "jq-1.7" || version == "jq-1.7.1",
        "jq 1.7.1 required, found {version}"
    );
    assert_programs_are_verbatim();

    let dir = tempfile::tempdir().unwrap();
    let corpus = corpus();
    let mut bad = Vec::new();
    let mut runs = 0;
    for (i, (name, bytes)) in corpus.iter().enumerate() {
        let file = dir.path().join(format!("in-{i}"));
        std::fs::write(&file, bytes).unwrap();
        for p in PROGS {
            let want = real_jq(p.flags, p.text, &file);
            runs += 1;
            let label = format!(
                "{} -{} {:?}",
                if p.file.is_empty() { "probe" } else { p.file },
                p.flags,
                p.text.trim()
            );
            bad.extend(check(name, &label, (p.rust)(bytes), (&want.0, want.1)));
        }
    }
    eprintln!(
        "jq_matches_jq: {} inputs x {} programs = {runs} runs, {} mismatches",
        corpus.len(),
        PROGS.len(),
        bad.len()
    );
    assert!(
        bad.is_empty(),
        "{} mismatches:\n{}",
        bad.len(),
        bad.iter().take(40).cloned().collect::<Vec<_>>().join("\n")
    );
}
