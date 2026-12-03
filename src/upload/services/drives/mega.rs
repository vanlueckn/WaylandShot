//! MEGA: email/password login (v1 legacy and v2 PBKDF2 accounts, RSA session decryption),
//! client-side AES-128-CTR encrypted upload with chunk MACs, node creation and public link export.

use super::*;
use crate::upload::http;
use crate::upload::{FileRequest, UploadResult};
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use aes::{Aes128, Block};
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use base64::{Engine, alphabet};
use hmac::{Hmac, Mac};
use num_bigint::BigUint;
use reqwest::blocking::Client;
use serde_json::json;
use sha2::Sha512;
use std::time::Duration;

const API_URL: &str = "https://g.api.mega.co.nz/cs";

const B64: GeneralPurpose = GeneralPurpose::new(
    &alphabet::URL_SAFE,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

fn b64e(data: &[u8]) -> String {
    B64.encode(data)
}

fn b64d(s: &str) -> Result<Vec<u8>> {
    // MEGA sometimes uses the standard alphabet; normalise to URL-safe.
    let s: String = s
        .trim()
        .chars()
        .map(|c| match c {
            '+' => '-',
            '/' => '_',
            c => c,
        })
        .filter(|c| *c != '=')
        .collect();
    B64.decode(s.as_bytes()).context("invalid base64 from MEGA")
}

// ---------------------------------------------------------------------------------------
// Crypto primitives

fn cipher(key: &[u8]) -> Aes128 {
    Aes128::new_from_slice(&key[..16]).expect("16-byte key")
}

fn ecb_encrypt(key: &[u8], data: &[u8]) -> Vec<u8> {
    let c = cipher(key);
    let mut out = data.to_vec();
    for b in out.as_chunks_mut::<16>().0 {
        c.encrypt_block(Block::from_mut_slice(b));
    }
    out
}

fn ecb_decrypt(key: &[u8], data: &[u8]) -> Vec<u8> {
    let c = cipher(key);
    let mut out = data.to_vec();
    for b in out.as_chunks_mut::<16>().0 {
        c.decrypt_block(Block::from_mut_slice(b));
    }
    out
}

/// AES-CBC with a zero IV (MEGA's attribute encryption). `data` must be block aligned.
fn cbc_encrypt(key: &[u8], data: &[u8]) -> Vec<u8> {
    let c = cipher(key);
    let mut prev = [0u8; 16];
    let mut out = Vec::with_capacity(data.len());
    for b in data.as_chunks::<16>().0 {
        let mut blk = [0u8; 16];
        for i in 0..16 {
            blk[i] = b[i] ^ prev[i];
        }
        c.encrypt_block(Block::from_mut_slice(&mut blk));
        prev = blk;
        out.extend_from_slice(&blk);
    }
    out
}

/// Big-endian 32-bit words, zero padded (MEGA's `str_to_a32`).
fn str_to_a32(data: &[u8]) -> Vec<u32> {
    data.chunks(4)
        .map(|c| {
            let mut w = [0u8; 4];
            w[..c.len()].copy_from_slice(c);
            u32::from_be_bytes(w)
        })
        .collect()
}

fn a32_to_bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_be_bytes()).collect()
}

/// Fixed plaintext block defined by MEGA's legacy (v1) login protocol. It is
/// not a key: it is the block that gets encrypted with the password-derived
/// keys, so it must stay byte-for-byte identical to the official clients.
const V1_KEY_SEED: [u8; 16] = [
    0x93, 0xC4, 0x67, 0xE3, 0x7D, 0xB0, 0xC7, 0xA4, 0xD1, 0xBE, 0x3F, 0x81, 0x01, 0x52, 0xCB, 0x56,
];

/// Legacy (v1) password key: 65536 rounds of AES over the password-derived keys.
fn prepare_key_v1(password: &[u8]) -> [u8; 16] {
    let words = str_to_a32(password);
    let ciphers: Vec<Aes128> = words
        .chunks(4)
        .map(|c| {
            let mut k = [0u32; 4];
            k[..c.len()].copy_from_slice(c);
            cipher(&a32_to_bytes(&k))
        })
        .collect();
    let mut pkey = V1_KEY_SEED;
    for _ in 0..0x10000 {
        for c in &ciphers {
            c.encrypt_block(Block::from_mut_slice(&mut pkey));
        }
    }
    pkey
}

/// Legacy (v1) user hash of the lower-cased email.
fn stringhash_v1(email: &str, key: &[u8; 16]) -> String {
    let s32 = str_to_a32(email.as_bytes());
    let mut h32 = [0u32; 4];
    for (i, w) in s32.iter().enumerate() {
        h32[i % 4] ^= w;
    }
    let c = cipher(key);
    let mut h = a32_to_bytes(&h32);
    for _ in 0..0x4000 {
        c.encrypt_block(Block::from_mut_slice(&mut h));
    }
    let mut out = Vec::with_capacity(8);
    out.extend_from_slice(&h[0..4]);
    out.extend_from_slice(&h[8..12]);
    b64e(&out)
}

fn pbkdf2_sha512(password: &[u8], salt: &[u8], rounds: u32, len: usize) -> Vec<u8> {
    let mac = <Hmac<Sha512> as Mac>::new_from_slice(password).expect("hmac accepts any key length");
    let mut out = Vec::with_capacity(len);
    let mut block_index = 1u32;
    while out.len() < len {
        let mut m = mac.clone();
        m.update(salt);
        m.update(&block_index.to_be_bytes());
        let mut u = m.finalize().into_bytes();
        let mut t = u;
        for _ in 1..rounds {
            let mut m = mac.clone();
            m.update(&u);
            u = m.finalize().into_bytes();
            for (a, b) in t.iter_mut().zip(u.iter()) {
                *a ^= b;
            }
        }
        out.extend_from_slice(&t);
        block_index += 1;
    }
    out.truncate(len);
    out
}

/// Parse `count` MPIs (2-byte big-endian bit length + bytes).
fn parse_mpis(data: &[u8], count: usize) -> Result<Vec<BigUint>> {
    let mut pos = 0;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        if pos + 2 > data.len() {
            bail!("truncated MPI");
        }
        let bits = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
        let len = bits.div_ceil(8);
        pos += 2;
        if pos + len > data.len() {
            bail!("truncated MPI");
        }
        out.push(BigUint::from_bytes_be(&data[pos..pos + len]));
        pos += len;
    }
    Ok(out)
}

/// Decrypt the RSA-encrypted session id (`csid`) with the decrypted private key (p, q, d, u).
fn decrypt_csid(privk: &[u8], csid: &[u8]) -> Result<String> {
    let k = parse_mpis(privk, 4).context("invalid RSA private key")?;
    let (p, q, d) = (&k[0], &k[1], &k[2]);
    let n = p * q;
    let c = parse_mpis(csid, 1).context("invalid csid")?.remove(0);
    let m = c.modpow(d, &n).to_bytes_be();
    if m.len() < 43 {
        bail!("decrypted session id too short");
    }
    Ok(b64e(&m[..43]))
}

/// MEGA's upload chunk layout: 128 KiB, 256 KiB, … growing by 128 KiB up to 1 MiB, then 1 MiB.
fn chunk_bounds(size: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let (mut p, mut s) = (0usize, 0x20000usize);
    while p + s < size {
        out.push((p, s));
        p += s;
        if s < 0x100000 {
            s += 0x20000;
        }
    }
    out.push((p, size - p));
    out
}

/// AES-128-CTR with MEGA's counter layout (nonce || 64-bit big-endian block index).
fn ctr_apply(c: &Aes128, nonce: &[u8; 8], offset: usize, data: &mut [u8]) {
    debug_assert_eq!(offset % 16, 0);
    let first = (offset / 16) as u64;
    for (idx, chunk) in (first..).zip(data.chunks_mut(16)) {
        let mut ks = [0u8; 16];
        ks[..8].copy_from_slice(nonce);
        ks[8..].copy_from_slice(&idx.to_be_bytes());
        c.encrypt_block(Block::from_mut_slice(&mut ks));
        for (a, b) in chunk.iter_mut().zip(ks.iter()) {
            *a ^= b;
        }
    }
}

/// CBC-MAC of a plaintext chunk, starting from nonce || nonce.
fn chunk_mac(c: &Aes128, nonce: &[u8; 8], chunk: &[u8]) -> [u8; 16] {
    let mut mac = [0u8; 16];
    mac[..8].copy_from_slice(nonce);
    mac[8..].copy_from_slice(nonce);
    for b in chunk.chunks(16) {
        for (m, x) in mac.iter_mut().zip(b.iter()) {
            *m ^= x;
        }
        c.encrypt_block(Block::from_mut_slice(&mut mac));
    }
    mac
}

/// Condense the chunk MACs into the 8-byte meta MAC.
fn meta_mac(c: &Aes128, macs: &[[u8; 16]]) -> [u8; 8] {
    let mut fm = [0u8; 16];
    for m in macs {
        for (a, b) in fm.iter_mut().zip(m.iter()) {
            *a ^= b;
        }
        c.encrypt_block(Block::from_mut_slice(&mut fm));
    }
    let w = str_to_a32(&fm);
    let mut out = [0u8; 8];
    out[..4].copy_from_slice(&(w[0] ^ w[1]).to_be_bytes());
    out[4..].copy_from_slice(&(w[2] ^ w[3]).to_be_bytes());
    out
}

/// 32-byte node key: (filekey XOR (nonce||metamac)) || nonce || metamac.
fn node_key(file_key: &[u8; 16], nonce: &[u8; 8], mac: &[u8; 8]) -> [u8; 32] {
    let mut k = [0u8; 32];
    for i in 0..16 {
        let x = if i < 8 { nonce[i] } else { mac[i - 8] };
        k[i] = file_key[i] ^ x;
    }
    k[16..24].copy_from_slice(nonce);
    k[24..].copy_from_slice(mac);
    k
}

fn encrypt_attrs(file_key: &[u8; 16], name: &str) -> String {
    let mut a = format!("MEGA{}", json!({ "n": name })).into_bytes();
    let pad = (16 - a.len() % 16) % 16;
    a.extend(std::iter::repeat_n(0u8, pad));
    b64e(&cbc_encrypt(file_key, &a))
}

// ---------------------------------------------------------------------------------------
// API

#[derive(Debug)]
struct MegaError(i64);

impl std::fmt::Display for MegaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self.0 {
            -1 => "internal error",
            -2 => "invalid arguments",
            -3 => "try again",
            -4 => "rate limited",
            -5 => "upload failed",
            -6 => "too many concurrent requests",
            -7 => "out of range",
            -8 => "expired",
            -9 => "not found (wrong email or password?)",
            -10 => "circular linkage",
            -11 => "access denied",
            -12 => "already exists",
            -13 => "incomplete",
            -14 => "invalid key / decryption error",
            -15 => "invalid or expired session",
            -16 => "account blocked",
            -17 => "over quota",
            -18 => "temporarily unavailable",
            -19 => "too many connections",
            -26 => "two-factor authentication code required",
            _ => "unknown error",
        };
        write!(f, "MEGA error {}: {name}", self.0)
    }
}

impl std::error::Error for MegaError {}

struct Api {
    client: Client,
    seq: u64,
    sid: String,
}

impl Api {
    fn new() -> Self {
        Self {
            client: http::client(),
            seq: rand::thread_rng().gen_range(0..0xFFFF_FFFF),
            sid: String::new(),
        }
    }

    fn req(&mut self, cmd: Value) -> Result<Value> {
        let mut delay = Duration::from_millis(250);
        for attempt in 0..7 {
            let mut q = vec![("id", self.seq.to_string())];
            self.seq += 1;
            if !self.sid.is_empty() {
                q.push(("sid", self.sid.clone()));
            }
            let text = http::send_text(self.client.post(API_URL).query(&q).json(&json!([cmd])))?;
            let v = parse_json(&text)?;
            let item = match &v {
                Value::Array(a) => a.first().cloned().unwrap_or(Value::Null),
                other => other.clone(),
            };
            if let Some(code) = item.as_i64().filter(|c| *c < 0) {
                if code == -3 && attempt < 6 {
                    std::thread::sleep(delay);
                    delay *= 2;
                    continue;
                }
                return Err(MegaError(code).into());
            }
            return Ok(item);
        }
        Err(MegaError(-3).into())
    }
}

fn login(api: &mut Api, cfg: &mut Value) -> Result<()> {
    let email = cfg.str("email").trim().to_lowercase();
    let password = cfg.str("password");
    if email.is_empty() || password.is_empty() {
        bail!("Enter your MEGA email and password first");
    }
    api.sid.clear();
    let pre = api.req(json!({ "a": "us0", "user": email }))?;
    let (pkey, uh) = if pre.get("v").and_then(Value::as_i64) == Some(2) {
        let salt = b64d(
            pre.get("s")
                .and_then(Value::as_str)
                .context("no salt in prelogin response")?,
        )?;
        let dk = pbkdf2_sha512(password.as_bytes(), &salt, 100_000, 32);
        let pk: [u8; 16] = dk[..16].try_into().context("derived key too short")?;
        (pk, b64e(&dk[16..32]))
    } else {
        let pk = prepare_key_v1(password.as_bytes());
        let uh = stringhash_v1(&email, &pk);
        (pk, uh)
    };
    let mut cmd = json!({ "a": "us", "user": email, "uh": uh });
    let mfa = cfg.str("mfa_code").trim().to_string();
    if !mfa.is_empty() {
        cmd["mfa"] = json!(mfa);
    }
    let res = match api.req(cmd) {
        Err(e) if matches!(e.downcast_ref::<MegaError>(), Some(MegaError(-26))) => {
            bail!(
                "This account uses two-factor authentication: enter the current 2FA code and log in again"
            )
        }
        r => r?,
    };
    let k = b64d(
        res.get("k")
            .and_then(Value::as_str)
            .context("no master key in login response")?,
    )?;
    if k.len() < 16 {
        bail!("invalid master key");
    }
    let master = ecb_decrypt(&pkey, &k[..16]);

    let sid = if let Some(tsid) = res.get("tsid").and_then(Value::as_str) {
        let t = b64d(tsid)?;
        if t.len() < 32 || ecb_encrypt(&master, &t[..16]) != t[t.len() - 16..] {
            bail!("Wrong password (temporary session check failed)");
        }
        tsid.to_string()
    } else if let Some(csid) = res.get("csid").and_then(Value::as_str) {
        let privk = b64d(
            res.get("privk")
                .and_then(Value::as_str)
                .context("no private key in login response")?,
        )?;
        let privk = ecb_decrypt(&master, &privk[..privk.len() / 16 * 16]);
        decrypt_csid(&privk, &b64d(csid)?).context("Wrong password (could not decrypt session)")?
    } else {
        bail!("Unexpected login response (no session id)");
    };
    api.sid = sid.clone();
    cfg.set("session_id", sid);
    cfg.set("master_key", b64e(&master));
    cfg.set("root_handle", "");
    Ok(())
}

fn root_handle(api: &mut Api, cfg: &mut Value) -> Result<String> {
    let cached = cfg.str("root_handle");
    if !cached.is_empty() {
        return Ok(cached);
    }
    let files = api.req(json!({ "a": "f", "c": 1 }))?;
    let root = files
        .get("f")
        .and_then(Value::as_array)
        .and_then(|a| {
            a.iter()
                .find(|n| n.get("t").and_then(Value::as_i64) == Some(2))
        })
        .and_then(|n| n.get("h").and_then(Value::as_str))
        .context("could not find the Cloud Drive root folder")?
        .to_string();
    cfg.set("root_handle", root.as_str());
    Ok(root)
}

fn do_upload(
    api: &mut Api,
    cfg: &mut Value,
    ctx: &UploadContext,
    req: &FileRequest,
) -> Result<UploadResult> {
    let master = b64d(&cfg.str("master_key"))?;
    if master.len() != 16 {
        bail!("invalid stored MEGA master key; log in again");
    }
    let mut target = cfg.str("folder_handle").trim().to_string();
    if target.is_empty() {
        target = root_handle(api, cfg)?;
    }
    let size = req.data.len();
    let ul = api.req(json!({ "a": "u", "s": size }))?;
    let upload_url = ul
        .get("p")
        .and_then(Value::as_str)
        .context("no upload URL from MEGA")?
        .to_string();

    let mut rng = rand::thread_rng();
    let file_key: [u8; 16] = rng.r#gen();
    let nonce: [u8; 8] = rng.r#gen();
    let c = cipher(&file_key);

    let mut macs = Vec::new();
    let mut handle = String::new();
    for (start, len) in chunk_bounds(size) {
        check_cancel(ctx)?;
        let plain = &req.data[start..start + len];
        macs.push(chunk_mac(&c, &nonce, plain));
        let mut enc = plain.to_vec();
        ctr_apply(&c, &nonce, start, &mut enc);
        let text = http::send_text(
            api.client
                .post(format!("{upload_url}/{start}"))
                .body(chunk_body(&enc, start as u64, size as u64, ctx)),
        )?;
        let text = text.trim();
        if let Ok(code) = text.parse::<i64>()
            && code < 0
        {
            return Err(MegaError(code).into());
        }
        if !text.is_empty() {
            handle = text.to_string();
        }
    }
    if handle.is_empty() {
        bail!("MEGA did not return an upload completion handle");
    }

    let mac = meta_mac(&c, &macs);
    let key = node_key(&file_key, &nonce, &mac);
    let node = json!({
        "h": handle,
        "t": 0,
        "a": encrypt_attrs(&file_key, req.file_name),
        "k": b64e(&ecb_encrypt(&master, &key)),
    });
    let created = api.req(json!({ "a": "p", "t": target, "n": [node] }))?;
    let node_handle = created
        .get("f")
        .and_then(|f| f.get(0))
        .and_then(|n| n.get("h"))
        .and_then(Value::as_str)
        .context("no node handle in MEGA response")?
        .to_string();
    let public = api.req(json!({ "a": "l", "n": node_handle }))?;
    let ph = public.as_str().context("no public handle from MEGA")?;
    let mut r = UploadResult::url(format!("https://mega.nz/file/{ph}#{}", b64e(&key)));
    r.response = created.to_string();
    Ok(r)
}

pub struct Mega;

impl Service for Mega {
    fn id(&self) -> &str {
        "mega"
    }
    fn name(&self) -> &str {
        "MEGA"
    }
    fn categories(&self) -> &[Category] {
        CATS
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("email", "Email", ""),
            Field::password("password", "Password"),
            Field::text("mfa_code", "2FA code", "").help(
                "Only for accounts with two-factor authentication: enter the current code, then press Log in. \
                 The session is reused afterwards",
            ),
            Field::action("authorize", "Log in…"),
            Field::action("logout", "Log out"),
            Field::text("folder_handle", "Parent folder handle (optional)", "").help(
                "Handle from the folder URL (mega.nz/fm/<handle>). Empty = Cloud Drive root",
            ),
        ]
    }
    fn is_configured(&self, cfg: &Value) -> bool {
        !cfg.str("email").is_empty()
            && (!cfg.str("password").is_empty() || !cfg.str("session_id").is_empty())
    }
    fn action(&self, cfg: &mut Value, action: &str) -> Result<String> {
        match action {
            "authorize" => {
                let mut api = Api::new();
                login(&mut api, cfg)?;
                cfg.set("mfa_code", "");
                Ok("Logged in to MEGA".into())
            }
            "logout" => {
                for k in ["session_id", "master_key", "root_handle"] {
                    cfg.set(k, "");
                }
                Ok("Logged out".into())
            }
            _ => bail!("unknown action {action}"),
        }
    }
    fn upload_file(
        &self,
        cfg: &mut Value,
        ctx: &UploadContext,
        req: &FileRequest,
    ) -> Result<UploadResult> {
        if req.data.is_empty() {
            bail!("MEGA: empty files cannot be uploaded");
        }
        let mut api = Api::new();
        api.sid = cfg.str("session_id");
        if api.sid.is_empty() || cfg.str("master_key").is_empty() {
            login(&mut api, cfg)?;
        }
        match do_upload(&mut api, cfg, ctx, req) {
            Err(e) if matches!(e.downcast_ref::<MegaError>(), Some(MegaError(-15))) => {
                login(&mut api, cfg).context("session expired and re-login failed")?;
                do_upload(&mut api, cfg, ctx, req)
            }
            r => r,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_fips197() {
        let key: Vec<u8> = (0u8..16).collect();
        let pt = hex::decode("00112233445566778899aabbccddeeff").unwrap();
        let ct = ecb_encrypt(&key, &pt);
        assert_eq!(hex::encode(&ct), "69c4e0d86a7b0430d8cdb78070b4c55a");
        assert_eq!(ecb_decrypt(&key, &ct), pt);
        // Single-block CBC with zero IV equals ECB.
        assert_eq!(cbc_encrypt(&key, &pt), ct);
    }

    #[test]
    fn pbkdf2_vector() {
        // PBKDF2-HMAC-SHA512("password", "salt", 1)
        let dk = pbkdf2_sha512(b"password", b"salt", 1, 64);
        assert_eq!(
            hex::encode(dk),
            "867f70cf1ade02cff3752599a3a53dc4af34c7a669815ae5d513554e1c8cf252c02d470a285a0501bad999bfe943c08f050235d7d68b1da55e63f73b60a57fce"
        );
        // 2 iterations
        let dk = pbkdf2_sha512(b"password", b"salt", 2, 64);
        assert_eq!(
            hex::encode(dk),
            "e1d9c16aa681708a45f5c7c4e215ceb66e011a2e9f0040713f18aefdb866d53cf76cab2868a39b9f7840edce4fef5a82be67335c77a6068e04112754f27ccf4e"
        );
    }

    #[test]
    fn a32_roundtrip() {
        assert_eq!(str_to_a32(b"abcde"), vec![0x61626364, 0x65000000]);
        assert_eq!(a32_to_bytes(&[0x01020304]), vec![1, 2, 3, 4]);
    }

    #[test]
    fn chunks() {
        assert_eq!(chunk_bounds(10), vec![(0, 10)]);
        assert_eq!(chunk_bounds(0x20000), vec![(0, 0x20000)]);
        assert_eq!(chunk_bounds(0x20001), vec![(0, 0x20000), (0x20000, 1)]);
        let b = chunk_bounds(10 * 1024 * 1024);
        let sizes: Vec<usize> = b.iter().map(|c| c.1).take(9).collect();
        assert_eq!(
            sizes,
            vec![
                0x20000, 0x40000, 0x60000, 0x80000, 0xA0000, 0xC0000, 0xE0000, 0x100000, 0x100000
            ]
        );
        assert_eq!(b.iter().map(|c| c.1).sum::<usize>(), 10 * 1024 * 1024);
        for w in b.windows(2) {
            assert_eq!(w[0].0 + w[0].1, w[1].0);
            assert_eq!(w[1].0 % 16, 0);
        }
    }

    #[test]
    fn ctr_chunked_equals_whole() {
        let c = cipher(&[7u8; 16]);
        let nonce = [1, 2, 3, 4, 5, 6, 7, 8];
        let data: Vec<u8> = (0..1000u32).map(|i| (i * 31) as u8).collect();
        let mut whole = data.clone();
        ctr_apply(&c, &nonce, 0, &mut whole);
        let mut parts = data.clone();
        let (a, b) = parts.split_at_mut(512);
        ctr_apply(&c, &nonce, 0, a);
        ctr_apply(&c, &nonce, 512, b);
        assert_eq!(whole, parts);
        assert_ne!(whole, data);
        // First keystream block = AES(nonce || 0).
        let mut ks = [0u8; 16];
        ks[..8].copy_from_slice(&nonce);
        let ks = ecb_encrypt(&[7u8; 16], &ks);
        assert_eq!(whole[0], data[0] ^ ks[0]);
        // CTR is its own inverse.
        ctr_apply(&c, &nonce, 0, &mut whole);
        assert_eq!(whole, data);
    }

    #[test]
    fn mac_and_node_key() {
        let key = [9u8; 16];
        let c = cipher(&key);
        let nonce = [0xAAu8; 8];
        // MAC of a partial block equals MAC of the zero-padded block.
        let m1 = chunk_mac(&c, &nonce, b"hello");
        let mut padded = b"hello".to_vec();
        padded.resize(16, 0);
        assert_eq!(m1, chunk_mac(&c, &nonce, &padded));
        let mut iv = [0xAAu8; 16];
        for (a, b) in iv.iter_mut().zip(padded.iter()) {
            *a ^= b;
        }
        assert_eq!(m1.to_vec(), ecb_encrypt(&key, &iv));

        let mm = meta_mac(&c, &[m1]);
        let fm = ecb_encrypt(&key, &m1);
        let w = str_to_a32(&fm);
        assert_eq!(mm.to_vec(), a32_to_bytes(&[w[0] ^ w[1], w[2] ^ w[3]]));

        let nk = node_key(&key, &nonce, &mm);
        // A MEGA client recovers the file key by folding the node key.
        let mut fk = [0u8; 16];
        for i in 0..16 {
            fk[i] = nk[i] ^ nk[i + 16];
        }
        assert_eq!(fk, key);
        assert_eq!(&nk[16..24], &nonce);
        assert_eq!(&nk[24..], &mm);
    }

    #[test]
    fn attrs_decrypt() {
        let key = [3u8; 16];
        let enc = b64d(&encrypt_attrs(&key, "shot.png")).unwrap();
        assert_eq!(enc.len() % 16, 0);
        // CBC decrypt with zero IV.
        let mut prev = [0u8; 16];
        let mut plain = Vec::new();
        for b in enc.chunks(16) {
            let d = ecb_decrypt(&key, b);
            plain.extend(d.iter().zip(prev.iter()).map(|(a, b)| a ^ b));
            prev.copy_from_slice(b);
        }
        let s = String::from_utf8(plain).unwrap();
        assert_eq!(s.trim_end_matches('\0'), "MEGA{\"n\":\"shot.png\"}");
    }

    #[test]
    fn rsa_session() {
        // Tiny textbook RSA key: p=61, q=53, n=3233, e=17, d=2753. Build MPIs and check decryption
        // plumbing using a 43+ byte message is impossible with this key, so test parse + modpow.
        fn mpi(n: &BigUint) -> Vec<u8> {
            let b = n.to_bytes_be();
            let mut v = (n.bits() as u16).to_be_bytes().to_vec();
            v.extend(b);
            v
        }
        let (p, q, d, u) = (
            BigUint::from(61u32),
            BigUint::from(53u32),
            BigUint::from(2753u32),
            BigUint::from(1u32),
        );
        let mut privk = Vec::new();
        for x in [&p, &q, &d, &u] {
            privk.extend(mpi(x));
        }
        let parsed = parse_mpis(&privk, 4).unwrap();
        assert_eq!(parsed, vec![p.clone(), q.clone(), d.clone(), u]);
        let c = BigUint::from(65u32).modpow(&BigUint::from(17u32), &(&p * &q));
        assert_eq!(c.modpow(&d, &(&p * &q)), BigUint::from(65u32));
        assert!(decrypt_csid(&privk, &mpi(&c)).is_err()); // too short for a session id
        assert!(parse_mpis(&[0, 16, 1], 1).is_err());
    }

    #[test]
    fn v1_key_seed_matches_protocol() {
        let words = [0x93C467E3, 0x7DB0C7A4, 0xD1BE3F81, 0x0152CB56];
        assert_eq!(V1_KEY_SEED.as_slice(), a32_to_bytes(&words).as_slice());
    }

    #[test]
    fn v1_key_is_deterministic() {
        let k1 = prepare_key_v1(b"secret");
        assert_eq!(k1, prepare_key_v1(b"secret"));
        assert_ne!(k1, prepare_key_v1(b"secreT"));
        let h = stringhash_v1("user@example.com", &k1);
        assert_eq!(b64d(&h).unwrap().len(), 8);
    }

    #[test]
    fn base64_variants() {
        assert_eq!(b64d("_-8").unwrap(), vec![0xff, 0xef]);
        assert_eq!(b64d("/+8=").unwrap(), vec![0xff, 0xef]);
        assert_eq!(b64e(&[0xff, 0xef]), "_-8");
    }
}
