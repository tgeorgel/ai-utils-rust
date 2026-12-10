//! The jq subset the vendor providers read their captures with, as jq 1.7.1
//! (Debian trixie, `1.7.1-6+deb13u4`) runs it. Not a jq interpreter: the
//! primitives the providers' programs are made of, and the `jq` run loop
//! that gives them their stdout and exit status.
//!
//! Measured against jq 1.7.1 (`tests/jq_diff.rs`), and read from its source
//! where a measurement needed explaining (`src/jv_parse.c`, `src/util.c`,
//! `src/main.c`, `src/jv_print.c`, `decNumberFromString`). What the
//! providers depend on:
//!
//! - **Input.** A capture holds zero or more documents, glued or not.
//!   jq processes each as soon as it is complete, so the outputs before a
//!   parse error stay; the error stops the stream and the run exits 5.
//!   With `-s` any parse error means no output at all.
//! - **`//` does not catch errors.** `.a // "x"` on a string aborts with an
//!   error (jq 1.7.1), and so does `.v.a` when `.v` is a number. Indexing
//!   `null` is not an error. [`get`] keeps the two apart.
//! - **Exit status.** The last document decides: an error in an earlier
//!   one is forgotten (`1 {"x":2}` with `.x` exits 0). See [`run`].
//! - **Numbers** keep their literal, canonicalised by decNumber:
//!   `1e3` prints `1E+3`, `0.10` stays `0.10`, `00` is `0`, `nan` is
//!   `null`, an exponent past ±999999999 is the largest double.
//! - **Strings**: invalid UTF-8 becomes U+FFFD (jq's own decoder, which
//!   differs from Rust's lossy one), a raw control byte is a parse error,
//!   `\u0000` is a NUL that `-r` prints as is.
//! - **Objects** keep their first-seen key order; a duplicate key replaces
//!   the value in place.

use std::collections::HashMap;
use std::fmt::{self, Write as _};

/// A JSON value as jq holds it.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(Number),
    String(String),
    Array(Vec<Value>),
    Object(Object),
}

/// A number with jq's literal: what `-r`, `-c` and `\(…)` print.
#[derive(Debug, Clone, PartialEq)]
pub struct Number(Num);

#[derive(Debug, Clone, PartialEq)]
enum Num {
    /// decNumber's scientific string of the literal.
    Literal(String),
    /// Past decNumber's exponent range: printed as the largest double.
    Infinite { negative: bool },
    /// `nan`, `NaN`, `sNaN`, …: printed as `null`.
    Nan,
}

impl Number {
    fn integer(i: usize) -> Number {
        Number(Num::Literal(i.to_string()))
    }

    /// The double jq converts the literal to (for `length`).
    pub fn as_f64(&self) -> f64 {
        match &self.0 {
            Num::Literal(s) => s.parse().unwrap_or(f64::NAN),
            Num::Infinite { negative: false } => f64::INFINITY,
            Num::Infinite { negative: true } => f64::NEG_INFINITY,
            Num::Nan => f64::NAN,
        }
    }
}

/// An object: first-seen key order, a duplicate key replaces in place.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Object {
    entries: Vec<(String, Value)>,
    index: HashMap<String, usize>,
}

impl Object {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.index.get(key).map(|&i| &self.entries[i].1)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.index.contains_key(key)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v))
    }

    fn insert(&mut self, key: String, value: Value) {
        match self.index.get(&key) {
            Some(&i) => self.entries[i].1 = value,
            None => {
                self.index.insert(key.clone(), self.entries.len());
                self.entries.push((key, value));
            }
        }
    }
}

/// A jq runtime error (`Cannot index string with "x"`, `has no keys`, …).
/// The message is not kept: every provider call sends jq's stderr to
/// `/dev/null`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("jq runtime error")
    }
}

impl std::error::Error for Error {}

// ── reading ────────────────────────────────────────────────────────────────

/// The documents of a capture, in order, and whether a parse error stopped
/// the stream (jq processes the documents before it, then exits 5).
pub fn stream(bytes: &[u8]) -> (Vec<Value>, bool) {
    let mut out = Vec::new();
    let broken = parse(bytes, &mut out).is_err();
    (out, broken)
}

/// `-s`: every document, or `None` when any part does not parse.
pub fn slurp(bytes: &[u8]) -> Option<Vec<Value>> {
    match stream(bytes) {
        (docs, false) => Some(docs),
        (_, true) => None,
    }
}

/// jq parses a file as one byte stream: `util.c` hands it over line by
/// line, losslessly (its `fgets` reader finds the length of a last line
/// without a newline from a 0xff-filled buffer, so NUL bytes survive).
fn parse(bytes: &[u8], out: &mut Vec<Value>) -> Result<(), ()> {
    const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
    // `jv_parser_set_buf`: a leading BOM is skipped; a partial one followed
    // by anything else is "Malformed BOM"; a partial one then EOF is empty.
    let mut skip = 0;
    while skip < BOM.len() && skip < bytes.len() {
        if bytes[skip] != BOM[skip] {
            if skip > 0 {
                return Err(());
            }
            break;
        }
        skip += 1;
    }
    let mut p = Parser::default();
    for &ch in &bytes[skip..] {
        if let Some(v) = p.scan(ch)? {
            out.push(v);
        }
    }
    if let Some(v) = p.eof()? {
        out.push(v);
    }
    Ok(())
}

/// `MAX_PARSING_DEPTH`: checked on `[` and `{`, against a stack that also
/// holds the pending object key, so 128 nested objects are the limit.
const MAX_DEPTH: usize = 256;

#[derive(Default)]
struct Parser {
    stack: Vec<Frame>,
    /// `p->next`: the value waiting for its container (or to be emitted).
    next: Option<Value>,
    /// Bytes of the literal or string being read.
    token: Vec<u8>,
    state: State,
}

enum Frame {
    Array(Vec<Value>),
    Object(Object),
    Key(String),
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Normal,
    Str,
    Escape,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Literal,
    Whitespace,
    Structure,
    Quote,
}

/// Only these four bytes are whitespace; any other byte outside a string
/// (letters, digits, NUL, form feed, 0x1E, non-ASCII) belongs to a literal.
fn classify(ch: u8) -> Class {
    match ch {
        b' ' | b'\t' | b'\r' | b'\n' => Class::Whitespace,
        b'"' => Class::Quote,
        b'[' | b',' | b']' | b'{' | b':' | b'}' => Class::Structure,
        _ => Class::Literal,
    }
}

impl Parser {
    /// One byte (`scan`). A value completed by this byte is returned only
    /// if the byte raises no error: `5]` loses the 5, as jq does.
    fn scan(&mut self, ch: u8) -> Result<Option<Value>, ()> {
        match self.state {
            State::Normal => {
                let class = classify(ch);
                let mut out = None;
                if class != Class::Literal {
                    self.check_literal()?;
                    out = self.check_done();
                }
                match class {
                    Class::Literal => self.token.push(ch),
                    Class::Whitespace => {}
                    Class::Quote => self.state = State::Str,
                    Class::Structure => self.structure(ch)?,
                }
                if let Some(v) = self.check_done() {
                    out = Some(v);
                }
                Ok(out)
            }
            State::Str if ch == b'"' => {
                self.found_string()?;
                self.state = State::Normal;
                Ok(self.check_done())
            }
            state => {
                self.token.push(ch);
                self.state = if ch == b'\\' && state == State::Str {
                    State::Escape
                } else {
                    State::Str
                };
                Ok(None)
            }
        }
    }

    fn eof(&mut self) -> Result<Option<Value>, ()> {
        if self.state != State::Normal {
            return Err(()); // Unfinished string at EOF
        }
        self.check_literal()?;
        if !self.stack.is_empty() {
            return Err(()); // Unfinished JSON term at EOF
        }
        Ok(self.next.take())
    }

    fn check_done(&mut self) -> Option<Value> {
        if self.stack.is_empty() {
            self.next.take()
        } else {
            None
        }
    }

    fn value(&mut self, v: Value) -> Result<(), ()> {
        if self.next.is_some() {
            return Err(()); // Expected separator between values
        }
        self.next = Some(v);
        Ok(())
    }

    /// `check_literal`: `true`, `false` and `null` exactly; anything else
    /// is a number for decNumber, read up to a NUL byte (jq hands it a C
    /// string), so `12\0x` is 12 while `tr\0ue` is an invalid literal.
    fn check_literal(&mut self) -> Result<(), ()> {
        if self.token.is_empty() {
            return Ok(());
        }
        let token = std::mem::take(&mut self.token);
        let exact = |word: &[u8], v: Value| if token == word { Ok(v) } else { Err(()) };
        let v = match token[0] {
            b't' => exact(b"true", Value::Bool(true))?,
            b'f' => exact(b"false", Value::Bool(false))?,
            b'n' if token.get(1) == Some(&b'u') => exact(b"null", Value::Null)?,
            _ => {
                let end = token.iter().position(|&b| b == 0).unwrap_or(token.len());
                Value::Number(number(&token[..end]).ok_or(())?)
            }
        };
        self.value(v)
    }

    /// `parse_token`.
    fn structure(&mut self, ch: u8) -> Result<(), ()> {
        match ch {
            b'[' | b'{' => {
                if self.stack.len() >= MAX_DEPTH || self.next.is_some() {
                    return Err(());
                }
                self.stack.push(if ch == b'[' {
                    Frame::Array(Vec::new())
                } else {
                    Frame::Object(Object::default())
                });
            }
            b':' => {
                let in_object = matches!(self.stack.last(), Some(Frame::Object(_)));
                match self.next.take() {
                    Some(Value::String(k)) if in_object => self.stack.push(Frame::Key(k)),
                    _ => return Err(()),
                }
            }
            b',' => {
                let v = self.next.take().ok_or(())?;
                match self.stack.last_mut() {
                    Some(Frame::Array(a)) => a.push(v),
                    Some(Frame::Key(_)) => self.set_key(v),
                    _ => return Err(()),
                }
            }
            b']' => {
                let Some(Frame::Array(a)) = self.stack.last_mut() else {
                    return Err(()); // Unmatched ']'
                };
                match self.next.take() {
                    Some(v) => a.push(v),
                    None if !a.is_empty() => return Err(()), // [1,]
                    None => {}
                }
                let Some(Frame::Array(a)) = self.stack.pop() else {
                    unreachable!()
                };
                self.next = Some(Value::Array(a));
            }
            b'}' => {
                match (self.next.take(), self.stack.last()) {
                    (_, None) => return Err(()),
                    (Some(v), Some(Frame::Key(_))) => self.set_key(v),
                    (Some(_), _) => return Err(()),
                    (None, Some(Frame::Object(o))) if o.is_empty() => {}
                    (None, _) => return Err(()),
                }
                let Some(Frame::Object(o)) = self.stack.pop() else {
                    unreachable!()
                };
                self.next = Some(Value::Object(o));
            }
            _ => unreachable!("not a structure byte"),
        }
        Ok(())
    }

    /// Pops the pending key into the object under it.
    fn set_key(&mut self, v: Value) {
        let Some(Frame::Key(k)) = self.stack.pop() else {
            unreachable!()
        };
        let Some(Frame::Object(o)) = self.stack.last_mut() else {
            unreachable!("a key is pushed on an object")
        };
        o.insert(k, v);
    }

    /// `found_string`: escapes first, on the raw bytes; then jq's UTF-8
    /// repair of the result. A lone low surrogate escape is encoded as is
    /// and so repaired to U+FFFD; a lone high one is a parse error.
    fn found_string(&mut self) -> Result<(), ()> {
        let t = std::mem::take(&mut self.token);
        let mut out = Vec::with_capacity(t.len());
        let mut i = 0;
        while i < t.len() {
            let c = t[i];
            i += 1;
            if c != b'\\' {
                if c <= 0x1f {
                    return Err(()); // control characters must be escaped
                }
                out.push(c);
                continue;
            }
            let e = *t.get(i).ok_or(())?;
            i += 1;
            match e {
                b'\\' | b'"' | b'/' => out.push(e),
                b'b' => out.push(0x08),
                b'f' => out.push(0x0c),
                b't' => out.push(b'\t'),
                b'n' => out.push(b'\n'),
                b'r' => out.push(b'\r'),
                b'u' => {
                    let mut cp = unhex4(t.get(i..i + 4).ok_or(())?).ok_or(())?;
                    i += 4;
                    if (0xD800..=0xDBFF).contains(&cp) {
                        let pair = t.get(i..i + 6).ok_or(())?;
                        if &pair[..2] != b"\\u" {
                            return Err(());
                        }
                        let lo = unhex4(&pair[2..]).ok_or(())?;
                        if !(0xDC00..=0xDFFF).contains(&lo) {
                            return Err(());
                        }
                        i += 6;
                        cp = 0x10000 + (((cp - 0xD800) << 10) | (lo - 0xDC00));
                    }
                    encode_utf8(cp, &mut out);
                }
                _ => return Err(()), // Invalid escape
            }
        }
        self.value(Value::String(repair_utf8(&out)))
    }
}

fn unhex4(h: &[u8]) -> Option<u32> {
    h.iter().try_fold(0u32, |acc, &c| {
        let n = (c as char).to_digit(16)?;
        Some((acc << 4) | n)
    })
}

/// `jvp_utf8_encode`, which also encodes surrogate code points.
fn encode_utf8(cp: u32, out: &mut Vec<u8>) {
    match cp {
        0..=0x7F => out.push(cp as u8),
        0x80..=0x7FF => out.extend([0xC0 | (cp >> 6) as u8, 0x80 | (cp & 0x3F) as u8]),
        0x800..=0xFFFF => out.extend([
            0xE0 | (cp >> 12) as u8,
            0x80 | ((cp >> 6) & 0x3F) as u8,
            0x80 | (cp & 0x3F) as u8,
        ]),
        _ => out.extend([
            0xF0 | (cp >> 18) as u8,
            0x80 | ((cp >> 12) & 0x3F) as u8,
            0x80 | ((cp >> 6) & 0x3F) as u8,
            0x80 | (cp & 0x3F) as u8,
        ]),
    }
}

/// `jvp_utf8_next`: one code point (`None` when invalid) and its length.
/// A sequence cut by the end of the string takes the rest of it, whatever
/// those bytes are (`"a\xf0ab"` is `a` + U+FFFD).
fn utf8_next(b: &[u8]) -> (Option<u32>, usize) {
    let first = b[0];
    let (length, bits) = match first {
        0x00..=0x7F => return (Some(u32::from(first)), 1),
        0xC2..=0xDF => (2, 0x1F),
        0xE0..=0xEF => (3, 0x0F),
        0xF0..=0xF4 => (4, 0x07),
        _ => return (None, 1), // continuation byte, C0, C1, F5..FF
    };
    if length > b.len() {
        return (None, b.len());
    }
    let mut cp = u32::from(first & bits);
    for (i, &ch) in b.iter().enumerate().take(length).skip(1) {
        if ch & 0xC0 != 0x80 {
            return (None, i);
        }
        cp = (cp << 6) | u32::from(ch & 0x3F);
    }
    let min = [0, 0, 0x80, 0x800, 0x10000][length];
    if cp < min || (0xD800..=0xDFFF).contains(&cp) || cp > 0x10FFFF {
        return (None, length);
    }
    (Some(cp), length)
}

/// `jv_string_sized`: each invalid sequence becomes one U+FFFD.
fn repair_utf8(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let (cp, len) = utf8_next(&b[i..]);
        s.push(cp.and_then(char::from_u32).unwrap_or('\u{FFFD}'));
        i += len;
    }
    s
}

// ── numbers ────────────────────────────────────────────────────────────────

/// decNumber's context in jq: emax 999999999, emin -999999999, and
/// 147483648 digits, so Etiny is -1147483646; rounding half-up.
const EMAX: i64 = 999_999_999;
const EMIN: i64 = -999_999_999;
const ETINY: i64 = EMIN - (147_483_648 - 1);

/// `jvp_literal_number_new`: `decNumberFromString`, with a NaN carrying a
/// non-zero payload refused (the CVE-2024-53427 fix Debian ships).
fn number(s: &[u8]) -> Option<Number> {
    let at = |i: usize| s.get(i).copied().unwrap_or(0);
    let (mut digits, mut dot, mut first, mut last) = (0i64, None, 0usize, None);
    let mut negative = false;
    let mut c = 0;
    loop {
        let ch = at(c);
        if ch.is_ascii_digit() {
            last = Some(c);
            digits += 1;
        } else if ch == b'.' && dot.is_none() {
            dot = Some(c);
            if c == first {
                first += 1;
            }
        } else if c == 0 && (ch == b'-' || ch == b'+') {
            first += 1;
            negative = ch == b'-';
        } else {
            break;
        }
        c += 1;
    }
    let mut exponent: i64 = 0;
    let Some(last) = last else {
        // No digit: Infinity / Inf / NaN / sNaN, caseless, or nothing.
        if c >= s.len() || dot.is_some() {
            return None;
        }
        let rest = s[c..].to_ascii_lowercase();
        if rest == b"infinity" || rest == b"inf" {
            return Some(Number(Num::Infinite { negative }));
        }
        let nan = rest.strip_prefix(b"s").unwrap_or(&rest);
        let payload = nan.strip_prefix(b"nan")?;
        return payload
            .iter()
            .all(|&b| b == b'0')
            .then_some(Number(Num::Nan));
    };
    if c < s.len() {
        if at(c) != b'e' && at(c) != b'E' {
            return None;
        }
        c += 1;
        let negative_exp = at(c) == b'-';
        if at(c) == b'-' || at(c) == b'+' {
            c += 1;
        }
        if c >= s.len() {
            return None;
        }
        while at(c) == b'0' && c + 1 < s.len() {
            c += 1;
        }
        let firstexp = c;
        let mut expa: i64 = 0;
        while at(c).is_ascii_digit() {
            expa = (expa * 10 + i64::from(at(c) - b'0')) % 10_000_000_000;
            c += 1;
        }
        if c < s.len() {
            return None;
        }
        // Ten digits or more may have wrapped: a certain overflow, except
        // up to 1999999999.
        if c >= firstexp + 10 && (c > firstexp + 10 || at(firstexp) > b'1') {
            expa = 2 * EMAX;
        }
        exponent = if negative_exp { -expa } else { expa };
    }
    // Leading zeros (and a dot among them) go; one zero stays.
    if at(first) == b'0' {
        let mut cc = first;
        while cc < last {
            if at(cc) == b'.' {
                cc += 1;
                first += 1;
                continue;
            }
            if at(cc) != b'0' {
                break;
            }
            digits -= 1;
            cc += 1;
            first += 1;
        }
    }
    if let Some(d) = dot.filter(|&d| d < last) {
        exponent -= (last - d) as i64;
    }
    let coeff: Vec<u8> = s[first..=last]
        .iter()
        .copied()
        .filter(|&b| b != b'.')
        .collect();
    debug_assert_eq!(coeff.len() as i64, digits);
    finalize(negative, coeff, exponent)
}

/// `decFinalize`: overflow to infinity, subnormals rounded to Etiny, zero
/// exponents clamped.
fn finalize(negative: bool, mut coeff: Vec<u8>, mut exponent: i64) -> Option<Number> {
    let zero = coeff == b"0";
    let n = coeff.len() as i64;
    if zero {
        exponent = exponent.clamp(ETINY, EMAX);
    } else if exponent + n - 1 > EMAX {
        return Some(Number(Num::Infinite { negative }));
    } else if exponent < ETINY {
        // Keep n - drop digits, half-up on the first dropped one.
        let drop = ETINY - exponent;
        let keep = (n - drop).max(0) as usize;
        let round_up = drop <= n && coeff[keep] >= b'5';
        coeff.truncate(keep);
        if round_up {
            increment(&mut coeff);
        }
        if coeff.is_empty() {
            coeff.push(b'0');
        }
        exponent = ETINY;
    }
    Some(Number(Num::Literal(to_sci(negative, &coeff, exponent))))
}

fn increment(digits: &mut Vec<u8>) {
    for d in digits.iter_mut().rev() {
        if *d == b'9' {
            *d = b'0';
        } else {
            *d += 1;
            return;
        }
    }
    digits.insert(0, b'1');
}

/// `decNumberToString` (to-scientific-string).
fn to_sci(negative: bool, coeff: &[u8], exponent: i64) -> String {
    let digits = std::str::from_utf8(coeff).expect("ASCII digits");
    let n = coeff.len() as i64;
    let adjusted = exponent + n - 1;
    let mut s = String::from(if negative { "-" } else { "" });
    if exponent <= 0 && adjusted >= -6 {
        let before = n + exponent;
        if exponent == 0 {
            s += digits;
        } else if before > 0 {
            let (a, b) = digits.split_at(before as usize);
            let _ = write!(s, "{a}.{b}");
        } else {
            let _ = write!(s, "0.{}{digits}", "0".repeat((-before) as usize));
        }
    } else {
        s += &digits[..1];
        if n > 1 {
            let _ = write!(s, ".{}", &digits[1..]);
        }
        let _ = write!(
            s,
            "E{}{}",
            if adjusted < 0 { '-' } else { '+' },
            adjusted.abs()
        );
    }
    s
}

// ── printing ───────────────────────────────────────────────────────────────

/// One `-r` output with its newline: a string as its bytes, anything else
/// in jq's default (2-space indented) form.
pub fn raw(v: &Value) -> Vec<u8> {
    let mut out = match v {
        Value::String(s) => s.as_bytes().to_vec(),
        _ => pretty(v).into_bytes(),
    };
    out.push(b'\n');
    out
}

/// `\(…)`: a string as it is, anything else compact.
pub fn interp(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        _ => compact(v),
    }
}

/// `-c` / `tojson`.
pub fn compact(v: &Value) -> String {
    let mut s = String::new();
    dump(v, None, &mut s);
    s
}

/// jq's default output form, without the newline.
pub fn pretty(v: &Value) -> String {
    let mut s = String::new();
    dump(v, Some(0), &mut s);
    s
}

/// `jv_dump_term`; `indent` is `Some(level)` when pretty.
fn dump(v: &Value, indent: Option<usize>, s: &mut String) {
    let newline = |s: &mut String, level: usize| {
        s.push('\n');
        s.push_str(&"  ".repeat(level));
    };
    match v {
        Value::Null => s.push_str("null"),
        Value::Bool(b) => s.push_str(if *b { "true" } else { "false" }),
        Value::Number(Number(n)) => match n {
            Num::Literal(l) => s.push_str(l),
            Num::Infinite { negative } => {
                s.push_str(if *negative { "-" } else { "" });
                s.push_str("1.7976931348623157e+308");
            }
            Num::Nan => s.push_str("null"),
        },
        Value::String(t) => dump_string(t, s),
        Value::Array(a) if a.is_empty() => s.push_str("[]"),
        Value::Object(o) if o.is_empty() => s.push_str("{}"),
        Value::Array(a) => {
            s.push('[');
            for (i, e) in a.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                if let Some(l) = indent {
                    newline(s, l + 1);
                }
                dump(e, indent.map(|l| l + 1), s);
            }
            if let Some(l) = indent {
                newline(s, l);
            }
            s.push(']');
        }
        Value::Object(o) => {
            s.push('{');
            for (i, (k, e)) in o.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                if let Some(l) = indent {
                    newline(s, l + 1);
                }
                dump_string(k, s);
                s.push_str(if indent.is_some() { ": " } else { ":" });
                dump(e, indent.map(|l| l + 1), s);
            }
            if let Some(l) = indent {
                newline(s, l);
            }
            s.push('}');
        }
    }
}

/// `jvp_dump_string`: `"` and `\` escaped, controls and DEL as `\b \t \n
/// \f \r` or `\u00xx`, everything else (non-ASCII included) as is.
fn dump_string(t: &str, s: &mut String) {
    s.push('"');
    for c in t.chars() {
        match c {
            '"' => s.push_str("\\\""),
            '\\' => s.push_str("\\\\"),
            '\u{8}' => s.push_str("\\b"),
            '\t' => s.push_str("\\t"),
            '\r' => s.push_str("\\r"),
            '\n' => s.push_str("\\n"),
            '\u{c}' => s.push_str("\\f"),
            '\0'..='\u{1f}' | '\u{7f}' => {
                let _ = write!(s, "\\u{:04x}", c as u32);
            }
            _ => s.push(c),
        }
    }
    s.push('"');
}

// ── program primitives ─────────────────────────────────────────────────────

/// The `//` rule: absent, `null` and `false` are falsy; `0`, `""` and NaN
/// are not.
pub fn truthy(v: Option<&Value>) -> bool {
    !matches!(v, None | Some(Value::Null) | Some(Value::Bool(false)))
}

/// `.key`. `Ok(None)` when the key is absent or the input is `null` (jq's
/// `null`); `Err` on any other non-object, an error `//` does not catch.
pub fn get<'a>(v: &'a Value, key: &str) -> Result<Option<&'a Value>, Error> {
    match v {
        Value::Null => Ok(None),
        Value::Object(o) => Ok(o.get(key)),
        _ => Err(Error),
    }
}

/// `.k1.k2…`, `null` propagating.
pub fn path<'a>(v: &'a Value, keys: &[&str]) -> Result<Option<&'a Value>, Error> {
    let mut cur = Some(v);
    for k in keys {
        cur = match cur {
            Some(x) => get(x, k)?,
            None => None,
        };
    }
    Ok(cur)
}

/// `.p1 // .p2 // …`: the first truthy path, left to right; `Ok(None)`
/// when none is (the caller supplies the right-hand fallback: `empty`,
/// `"n/a"`, or the last path's own value). An error stops the chain.
pub fn first_truthy<'a>(v: &'a Value, paths: &[&[&str]]) -> Result<Option<&'a Value>, Error> {
    for p in paths {
        let x = path(v, p)?;
        if truthy(x) {
            return Ok(x);
        }
    }
    Ok(None)
}

/// `length`: `null` 0, a number its absolute value, a string its code
/// points, an array or object its size; a boolean is an error.
pub fn length(v: &Value) -> Result<f64, Error> {
    Ok(match v {
        Value::Null => 0.0,
        Value::Bool(_) => return Err(Error),
        Value::Number(n) => n.as_f64().abs(),
        Value::String(s) => s.chars().count() as f64,
        Value::Array(a) => a.len() as f64,
        Value::Object(o) => o.len() as f64,
    })
}

/// `to_entries`: an object's keys in order, an array's indices (numbers);
/// anything else has no keys (an error, before any output).
pub fn to_entries(v: &Value) -> Result<Vec<(Value, &Value)>, Error> {
    match v {
        Value::Object(o) => Ok(o
            .iter()
            .map(|(k, e)| (Value::String(k.to_owned()), e))
            .collect()),
        Value::Array(a) => Ok(a
            .iter()
            .enumerate()
            .map(|(i, e)| (Value::Number(Number::integer(i)), e))
            .collect()),
        _ => Err(Error),
    }
}

// ── the run ────────────────────────────────────────────────────────────────

/// jq's command-line flags that matter here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Opts {
    /// `-s`
    pub slurp: bool,
    /// `-r`
    pub raw: bool,
    /// `-e`
    pub exit_status: bool,
}

/// What a jq invocation prints on stdout, and its exit status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub stdout: Vec<u8>,
    pub status: i32,
}

/// `JQ_OK_NO_OUTPUT`, `JQ_OK_NULL_KIND`, `JQ_ERROR_UNKNOWN` (`main.c`).
const NO_OUTPUT: i32 = -4;
const NULL_KIND: i32 = -1;
const ERROR: i32 = 5;

/// The outputs of one document.
pub struct Emit<'a> {
    raw: bool,
    stdout: &'a mut Vec<u8>,
    ret: i32,
}

impl Emit<'_> {
    /// Prints one output: under `-r` a string raw, otherwise jq's default
    /// form; then a newline.
    pub fn value(&mut self, v: &Value) {
        match v {
            Value::String(s) => self.string(s),
            _ => {
                self.ret = if truthy(Some(v)) { 0 } else { NULL_KIND };
                self.stdout.extend_from_slice(pretty(v).as_bytes());
                self.stdout.push(b'\n');
            }
        }
    }

    /// Prints one string output (an interpolation, a literal fallback).
    pub fn string(&mut self, s: &str) {
        self.ret = 0;
        if self.raw {
            self.stdout.extend_from_slice(s.as_bytes());
        } else {
            let mut q = String::new();
            dump_string(s, &mut q);
            self.stdout.extend_from_slice(q.as_bytes());
        }
        self.stdout.push(b'\n');
    }
}

/// `jq [-s] [-r] [-e] PROGRAM FILE`, the program being `program`, called
/// once per document (once, on the array, under `-s`). It prints through
/// [`Emit`] and returns `Err` where jq raises: the outputs printed before
/// the error stay, the document's remaining outputs do not happen.
///
/// The status, as `main.c` computes it: each document sets it (5 on an
/// error, 0 or "no output"), so only the last one counts; a parse error
/// (any, under `-s`) makes it 5. Without `-e` that is 5 or 0. With `-e`,
/// a last document with no output falls back to the last output seen
/// anywhere: 0 if truthy, 1 if `false`/`null`, 4 if there was none.
pub fn run<F>(bytes: &[u8], opts: Opts, mut program: F) -> Run
where
    F: FnMut(&Value, &mut Emit<'_>) -> Result<(), Error>,
{
    let (docs, broken) = if opts.slurp {
        match slurp(bytes) {
            Some(all) => (vec![Value::Array(all)], false),
            None => (Vec::new(), true),
        }
    } else {
        stream(bytes)
    };
    let mut stdout = Vec::new();
    let mut ret = NO_OUTPUT;
    let mut last_result = -1;
    for doc in &docs {
        let mut emit = Emit {
            raw: opts.raw,
            stdout: &mut stdout,
            ret: NO_OUTPUT,
        };
        ret = match program(doc, &mut emit) {
            Ok(()) => emit.ret,
            Err(Error) => ERROR,
        };
        if ret <= 0 && ret != NO_OUTPUT {
            last_result = i32::from(ret != NULL_KIND);
        }
    }
    if broken {
        ret = ERROR;
    }
    let status = if !opts.exit_status {
        ret.max(0)
    } else if ret != NO_OUTPUT {
        ret.abs()
    } else {
        match last_result {
            -1 => 4,
            0 => 1,
            _ => 0,
        }
    };
    Run { stdout, status }
}
