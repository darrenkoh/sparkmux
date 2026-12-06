//! Program Resume Protocol (`OSC 7577`) parser, streaming scanner, and HMAC verifier.
//!
//! Wire format:
//! `ESC ] 7577 ; key=value[:key=value...] (BEL | ESC \)`
//!
//! Recognized keys:
//! - `pid=<u32>` — PID of the reporting program
//! - `time=<u64>` — Unix timestamp in seconds
//! - `argv=<b64>,<b64>,...` — comma-separated Base64-encoded argv entries
//! - `mac=<hex>` — lowercase/uppercase hex HMAC-SHA256 of the payload without the `mac=...` field,
//!   keyed by the secret `OSC7577_TOKEN` provided to child processes
//! - `clear=1` (or `state=clear`) — clears any previously registered resume command for this pane

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use crate::error::Result;

pub const OSC7577_ENV_TOKEN: &str = "OSC7577_TOKEN";
const MAX_PAYLOAD_BYTES: usize = 8 * 1024;
const MAX_ARGV_ITEMS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Osc7577Report {
    pub pid: u32,
    pub time: u64,
    pub argv: Vec<String>,
    pub clear: bool,
}

/// Incremental byte-stream scanner for `ESC ] 7577 ; ... (BEL | ESC \)`.
/// Safe across arbitrary `%output` chunk boundaries and bounded in memory.
#[derive(Debug, Default)]
pub struct Osc7577Scanner {
    state: ScanState,
    buf: Vec<u8>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum ScanState {
    #[default]
    Ground,
    Esc,
    OscCode(u8),
    Payload,
    PayloadEsc,
    Drain,
    DrainEsc,
}

const PREFIX: &[u8] = b"7577;";

impl Osc7577Scanner {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed raw terminal output bytes and return any raw OSC 7577 payloads completed in this chunk.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut found = Vec::new();
        for &b in bytes {
            match self.state {
                ScanState::Ground => {
                    if b == 0x1b {
                        self.state = ScanState::Esc;
                    }
                }
                ScanState::Esc => {
                    if b == b']' {
                        self.state = ScanState::OscCode(0);
                    } else if b == 0x1b {
                        self.state = ScanState::Esc;
                    } else {
                        self.state = ScanState::Ground;
                    }
                }
                ScanState::OscCode(idx) => {
                    let i = idx as usize;
                    if i < PREFIX.len() && b == PREFIX[i] {
                        if i + 1 == PREFIX.len() {
                            self.buf.clear();
                            self.state = ScanState::Payload;
                        } else {
                            self.state = ScanState::OscCode(idx + 1);
                        }
                    } else if b == 0x1b {
                        self.state = ScanState::Esc;
                    } else {
                        self.state = ScanState::Ground;
                    }
                }
                ScanState::Payload => {
                    if b == 0x07 {
                        if let Ok(s) = std::str::from_utf8(&self.buf) {
                            found.push(s.to_string());
                        }
                        self.buf.clear();
                        self.state = ScanState::Ground;
                    } else if b == 0x1b {
                        self.state = ScanState::PayloadEsc;
                    } else if self.buf.len() < MAX_PAYLOAD_BYTES {
                        self.buf.push(b);
                    } else {
                        self.buf.clear();
                        self.state = ScanState::Drain;
                    }
                }
                ScanState::PayloadEsc => {
                    if b == b'\\' {
                        if let Ok(s) = std::str::from_utf8(&self.buf) {
                            found.push(s.to_string());
                        }
                        self.buf.clear();
                        self.state = ScanState::Ground;
                    } else if b == b']' {
                        self.buf.clear();
                        self.state = ScanState::OscCode(0);
                    } else {
                        self.buf.clear();
                        self.state = ScanState::Ground;
                    }
                }
                ScanState::Drain => {
                    if b == 0x07 {
                        self.state = ScanState::Ground;
                    } else if b == 0x1b {
                        self.state = ScanState::DrainEsc;
                    }
                }
                ScanState::DrainEsc => {
                    if b == b'\\' {
                        self.state = ScanState::Ground;
                    } else if b == 0x1b {
                        self.state = ScanState::DrainEsc;
                    } else {
                        self.state = ScanState::Drain;
                    }
                }
            }
        }
        found
    }

    /// Convenience helper: feed bytes and return all cryptographically verified reports.
    pub fn push_verified(&mut self, bytes: &[u8], token: &str) -> Vec<Osc7577Report> {
        self.push(bytes)
            .into_iter()
            .filter_map(|payload| parse_and_verify(&payload, token))
            .collect()
    }
}

/// Parse and verify an OSC 7577 payload against the secret `token`.
pub fn parse_and_verify(payload: &str, token: &str) -> Option<Osc7577Report> {
    if token.is_empty() || payload.is_empty() || payload.len() > MAX_PAYLOAD_BYTES {
        return None;
    }

    let mut pid: Option<u32> = None;
    let mut time: Option<u64> = None;
    let mut argv_raw: Option<&str> = None;
    let mut mac_hex: Option<&str> = None;
    let mut clear = false;
    let mut body_parts: Vec<&str> = Vec::new();

    for part in payload.split(':') {
        let (key, val) = part.split_once('=')?;
        match key {
            "mac" => {
                if mac_hex.is_some() {
                    return None;
                }
                mac_hex = Some(val);
            }
            "pid" => {
                pid = Some(val.parse::<u32>().ok()?);
                body_parts.push(part);
            }
            "time" => {
                time = Some(val.parse::<u64>().ok()?);
                body_parts.push(part);
            }
            "argv" => {
                argv_raw = Some(val);
                body_parts.push(part);
            }
            "clear" => {
                clear = val == "1" || val.eq_ignore_ascii_case("true");
                body_parts.push(part);
            }
            "state" => {
                if val.eq_ignore_ascii_case("clear") {
                    clear = true;
                }
                body_parts.push(part);
            }
            _ => {
                // Preserve unknown fields in the signed canonical body for forward compatibility.
                body_parts.push(part);
            }
        }
    }

    let mac_hex = mac_hex?;
    let expected_mac = decode_hex_32(mac_hex)?;
    let canonical_body = body_parts.join(":");
    let computed_mac = hmac_sha256(token.as_bytes(), canonical_body.as_bytes());
    if !ct_eq_32(&expected_mac, &computed_mac) {
        return None;
    }

    let pid = pid.filter(|&p| p > 0)?;
    let time = time.unwrap_or(0);

    if clear {
        return Some(Osc7577Report {
            pid,
            time,
            argv: Vec::new(),
            clear: true,
        });
    }

    let argv_raw = argv_raw?;
    if argv_raw.is_empty() {
        return Some(Osc7577Report {
            pid,
            time,
            argv: Vec::new(),
            clear: true,
        });
    }

    let mut argv = Vec::new();
    for encoded in argv_raw.split(',') {
        if argv.len() >= MAX_ARGV_ITEMS {
            return None;
        }
        let decoded = base64_decode(encoded)?;
        let arg = String::from_utf8(decoded).ok()?;
        if arg.contains('\0') || arg.contains('\n') || arg.contains('\r') {
            return None;
        }
        argv.push(arg);
    }
    if argv.is_empty() || argv[0].trim().is_empty() {
        return None;
    }

    Some(Osc7577Report {
        pid,
        time,
        argv,
        clear: false,
    })
}

/// Evaluate trust rules before executing an OSC 7577 command upon restore.
/// Programs are NOT trusted by default; the command basename must appear in
/// `osc7577_trust` (which also supports `"*"`) or `resume_allowlist`.
pub fn is_trusted_command(
    argv: &[String],
    osc7577_trust: &[String],
    resume_allowlist: &[String],
) -> bool {
    let Some(prog) = argv.first() else {
        return false;
    };
    if prog.trim().is_empty() {
        return false;
    }
    if argv
        .iter()
        .any(|a| a.contains('\0') || a.contains('\n') || a.contains('\r'))
    {
        return false;
    }
    let base = command_basename(prog);
    if base.is_empty() {
        return false;
    }
    if osc7577_trust
        .iter()
        .any(|rule| rule == "*" || rule.eq_ignore_ascii_case(base))
    {
        return true;
    }
    resume_allowlist
        .iter()
        .any(|rule| rule.eq_ignore_ascii_case(base))
}

pub fn command_basename(program: &str) -> &str {
    let trimmed = program.trim();
    trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed).trim()
}

/// Format a signed OSC 7577 escape sequence (primarily for testing and CLI tooling).
pub fn format_osc7577(pid: u32, time: u64, argv: &[&str], token: &str) -> String {
    let encoded_args: Vec<String> = argv
        .iter()
        .map(|arg| base64_encode(arg.as_bytes()))
        .collect();
    let body = format!("pid={pid}:time={time}:argv={}", encoded_args.join(","));
    let mac = hex_encode(&hmac_sha256(token.as_bytes(), body.as_bytes()));
    format!("\x1b]7577;{body}:mac={mac}\x1b\\")
}

/// Load or create a persistent 256-bit hex token (`0600`) for signing OSC 7577 messages.
pub fn load_or_create_token(dir: &Path) -> Result<String> {
    fs::create_dir_all(dir)?;
    let path = dir.join("osc7577_token");
    if let Ok(existing) = fs::read_to_string(&path) {
        let trimmed = existing.trim();
        if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(trimmed.to_ascii_lowercase());
        }
    }
    let bytes = random_bytes_32()?;
    let token = hex_encode(&bytes);
    let tmp = dir.join("osc7577_token.tmp");
    {
        #[cfg(unix)]
        let mut f = {
            use std::os::unix::fs::OpenOptionsExt;
            OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?
        };
        #[cfg(not(unix))]
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        f.write_all(token.as_bytes())?;
        f.write_all(b"\n")?;
        f.sync_all()?;
    }
    fs::rename(&tmp, &path)?;
    Ok(token)
}

fn random_bytes_32() -> Result<[u8; 32]> {
    let mut buf = [0u8; 32];
    #[cfg(unix)]
    {
        use std::io::Read;
        let mut f = fs::File::open("/dev/urandom")?;
        f.read_exact(&mut buf)?;
        Ok(buf)
    }
    #[cfg(not(unix))]
    {
        let _ = &mut buf;
        Err(Error::Command(
            "OS randomness unavailable on this platform".into(),
        ))
    }
}

fn ct_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

fn decode_hex_32(hex: &str) -> Option<[u8; 32]> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        let hi = hex_nibble(bytes[2 * i])?;
        let lo = hex_nibble(bytes[2 * i + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    if bytes.is_empty() {
        return Some(Vec::new());
    }
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    let mut saw_pad = false;
    for &b in bytes {
        if b == b'=' {
            saw_pad = true;
            continue;
        }
        if saw_pad {
            return None;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

/// Pure-Rust HMAC-SHA256 (RFC 2104 / FIPS 180-4).
pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = sha256(key);
        key_block[..32].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut o_key_pad = [0x5cu8; 64];
    let mut i_key_pad = [0x36u8; 64];
    for i in 0..64 {
        o_key_pad[i] ^= key_block[i];
        i_key_pad[i] ^= key_block[i];
    }

    let mut inner = Vec::with_capacity(64 + msg.len());
    inner.extend_from_slice(&i_key_pad);
    inner.extend_from_slice(msg);
    let inner_hash = sha256(&inner);

    let mut outer = [0u8; 96];
    outer[..64].copy_from_slice(&o_key_pad);
    outer[64..].copy_from_slice(&inner_hash);
    sha256(&outer)
}

/// Pure-Rust SHA-256 (FIPS 180-4).
pub fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_fips_vector() {
        assert_eq!(
            hex_encode(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex_encode(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn hmac_sha256_matches_rfc4231_case_2() {
        // RFC 4231 Test Case 2: key = "Jefe", data = "what do ya want for nothing?"
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            hex_encode(&mac),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn osc7577_roundtrip_and_chunked_scan() {
        let token = "deadbeef0123456789abcdef0123456789abcdef0123456789abcdef01234567";
        let seq = format_osc7577(
            74877,
            1_795_543_200,
            &["nvim", "-S", "/tmp/session.vim"],
            token,
        );
        let stream = format!("hello world{seq}trailing text");
        let mut scanner = Osc7577Scanner::new();
        let mut reports = Vec::new();
        // Feed 5 bytes at a time to exercise chunk boundaries.
        for chunk in stream.as_bytes().chunks(5) {
            reports.extend(scanner.push_verified(chunk, token));
        }
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].pid, 74877);
        assert_eq!(reports[0].time, 1_795_543_200);
        assert_eq!(reports[0].argv, vec!["nvim", "-S", "/tmp/session.vim"]);
        assert!(!reports[0].clear);
    }

    #[test]
    fn osc7577_rejects_spoofed_mac() {
        let token = "secret-token";
        let seq = format_osc7577(1234, 1000, &["rm", "-rf", "/"], "wrong-token");
        let mut scanner = Osc7577Scanner::new();
        let reports = scanner.push_verified(seq.as_bytes(), token);
        assert!(reports.is_empty());
    }

    #[test]
    fn osc7577_bel_terminator_and_clear() {
        let token = "tok";
        let body = "pid=42:time=999:clear=1";
        let mac = hex_encode(&hmac_sha256(token.as_bytes(), body.as_bytes()));
        let raw = format!("\x1b]7577;{body}:mac={mac}\x07");
        let mut scanner = Osc7577Scanner::new();
        let reports = scanner.push_verified(raw.as_bytes(), token);
        assert_eq!(reports.len(), 1);
        assert!(reports[0].clear);
        assert!(reports[0].argv.is_empty());
    }

    #[test]
    fn trust_rules_gate_commands() {
        let nvim = vec![
            "/usr/local/bin/nvim".to_string(),
            "-S".into(),
            "s.vim".into(),
        ];
        assert!(!is_trusted_command(&nvim, &[], &[]));
        assert!(is_trusted_command(&nvim, &["nvim".into()], &[]));
        assert!(is_trusted_command(&nvim, &["*".into()], &[]));
        assert!(is_trusted_command(&nvim, &[], &["nvim".into()]));
        let evil = vec!["nvim".into(), "a\nb".into()];
        assert!(!is_trusted_command(&evil, &["*".into()], &[]));
    }
}
