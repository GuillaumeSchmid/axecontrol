//! TONE3000 (tone3000.com) client: sign-in, the tone lists, a tone's models, model downloads.
//!
//! Not upstream. Follows the public API docs (https://www.tone3000.com/api, v1) and what
//! Axe-Edit III 1.15.04 does with it: OAuth 2.0 authorization code with PKCE (S256) through
//! the system browser and a one-shot `127.0.0.1` callback, bearer tokens refreshed 60 s
//! before they expire and once after a 401. As an independent integration it uses only the
//! Select flow and the bounded lists (favorited, created, downloaded, trending, latest).
//!
//! Each user registers AxeControl under their own account: the publishable key (`client_id`)
//! comes from tone3000.com settings and is stored with the tokens in
//! `$XDG_CONFIG_HOME/axecontrol/tone3000.json`, mode 0600.
//!
//! Requests block, so they run on their own thread (`spawn`), joined to the UI by channels
//! like the device worker.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const BASE: &str = "https://www.tone3000.com";
pub const SETTINGS_URL: &str = "https://www.tone3000.com/settings";
/// How long the browser sign-in may take.
const SIGN_IN_WAIT: Duration = Duration::from_secs(300);
/// Refresh a token this close to its expiry.
const REFRESH_MARGIN_MS: u64 = 60_000;
/// Largest callback request read (as Axe-Edit).
const MAX_REQUEST: usize = 16 * 1024;
const PAGE_SIZE: u32 = 50;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum T3kError {
    #[error("Your TONE3000 session has ended. Connect again.")]
    SignedOut,
    #[error("Too many requests. Wait a moment and try again.")]
    RateLimited,
    #[error("Could not reach TONE3000: {0}")]
    Network(String),
    #[error("{what} failed (HTTP {status}): {msg}")]
    Http {
        what: &'static str,
        status: u16,
        msg: String,
    },
    #[error("sign-in: {0}")]
    SignIn(String),
    #[error("{0}")]
    Other(String),
}

type Result<T> = std::result::Result<T, T3kError>;

// ---- stored settings ----

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    /// Epoch milliseconds.
    pub expires_at: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// The user's publishable key for AxeControl.
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub tokens: Option<Tokens>,
}

/// `$XDG_CONFIG_HOME/axecontrol/tone3000.json`, else `~/.config/...`.
pub fn settings_path() -> Option<PathBuf> {
    if cfg!(test) {
        return None; // tests never touch the user's files
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("axecontrol").join("tone3000.json"))
}

/// `$XDG_CACHE_HOME/axecontrol/tone3000/`, else `~/.cache/...`: downloaded models.
pub fn cache_dir() -> Option<PathBuf> {
    if cfg!(test) {
        return None; // tests never touch the user's files
    }
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("axecontrol").join("tone3000"))
}

pub fn load_settings(path: &Path) -> Settings {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Written owner-only: it holds the tokens.
pub fn save_settings(path: &Path, s: &Settings) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut f = opts.open(&tmp)?;
    f.write_all(serde_json::to_string_pretty(s)?.as_bytes())?;
    drop(f);
    std::fs::rename(tmp, path)
}

// ---- API types (the fields AxeControl shows) ----

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct User {
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
}

impl User {
    /// `display_name` is only set for verified creators.
    pub fn shown(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.username)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Tone {
    pub id: u64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub gear: String,
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub user: User,
    #[serde(default)]
    pub images: Option<Vec<String>>,
    #[serde(default)]
    pub a2_models_count: u32,
    #[serde(default)]
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct Model {
    pub id: u64,
    #[serde(default)]
    pub tone_id: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub model_url: String,
    #[serde(default)]
    pub size: Option<String>,
    #[serde(default)]
    pub architecture_version: Option<String>,
    #[serde(default)]
    pub content_hash: Option<String>,
}

#[derive(Deserialize)]
struct Page<T> {
    data: Vec<T>,
}

/// The gear labels TONE3000 shows.
pub fn gear_label(g: &str) -> &str {
    match g {
        "amp" => "Amp",
        "amp-cab" | "full-rig" => "Amp + Cab",
        "cab" => "Cabinet",
        "pedal" => "Pedal",
        "outboard" => "Outboard",
        "space" => "Space",
        "experimental" => "Experimental",
        other => other,
    }
}

pub fn format_label(f: &str) -> &str {
    match f {
        "nam" => "NAM",
        "ir" => "IR",
        other => other,
    }
}

/// The lists an independent integration may show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    Favorited,
    Created,
    Downloaded,
    Trending,
    Latest,
}

impl List {
    pub const ALL: [List; 5] = [
        List::Favorited,
        List::Created,
        List::Downloaded,
        List::Trending,
        List::Latest,
    ];
    pub fn label(self) -> &'static str {
        match self {
            List::Favorited => "Favorites",
            List::Created => "Created",
            List::Downloaded => "Downloaded",
            List::Trending => "Trending",
            List::Latest => "Latest",
        }
    }
    fn path(self) -> &'static str {
        match self {
            List::Favorited => "/api/v1/tones/favorited",
            List::Created => "/api/v1/tones/created",
            List::Downloaded => "/api/v1/tones/downloaded",
            List::Trending => "/api/v1/tones/trending",
            List::Latest => "/api/v1/tones/latest",
        }
    }
}

// ---- small encoders ----

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Base64url without padding (RFC 4648 section 5), for PKCE.
pub fn b64url(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = c
            .iter()
            .enumerate()
            .fold(0u32, |a, (i, &b)| a | u32::from(b) << (16 - 8 * i));
        for i in 0..=c.len() {
            out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

pub fn pkce_challenge(verifier: &str) -> String {
    use sha2::Digest;
    b64url(&sha2::Sha256::digest(verifier.as_bytes()))
}

/// `n` bytes from the OS random source, base64url.
fn random_token(n: usize) -> Result<String> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).map_err(|e| T3kError::Other(format!("random: {e}")))?;
    Ok(b64url(&b))
}

/// Percent-encoding for query and form values (RFC 3986 unreserved kept).
pub fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn query(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={}", pct(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The authorize URL of the sign-in, with the Select flow when `select`.
pub fn authorize_url(
    client_id: &str,
    redirect: &str,
    challenge: &str,
    state: &str,
    select: bool,
) -> String {
    let mut p = vec![
        ("client_id", client_id),
        ("redirect_uri", redirect),
        ("response_type", "code"),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256"),
        ("state", state),
    ];
    if select {
        // NAM A2 only: what NAM 1 and NAM 2 run.
        p.extend([
            ("prompt", "select_tone"),
            ("format", "nam"),
            ("architecture", "2"),
            ("preview", "true"),
        ]);
    }
    format!("{BASE}/api/v1/oauth/authorize?{}", query(&p))
}

/// What the browser brought back to `/callback`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Callback {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
    pub tone_id: Option<u64>,
}

/// The query of a `GET /callback?...` request line; `None` for any other request.
pub fn parse_callback(request: &str) -> Option<Callback> {
    let line = request.lines().next()?;
    let target = line.strip_prefix("GET ")?.split(' ').next()?;
    let (path, q) = target.split_once('?').unwrap_or((target, ""));
    if path != "/callback" {
        return None;
    }
    let mut cb = Callback::default();
    for kv in q.split('&') {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        let v = pct_decode(v);
        match k {
            "code" => cb.code = Some(v),
            "state" => cb.state = Some(v),
            "error" => cb.error = Some(v),
            "tone_id" => cb.tone_id = v.parse().ok(),
            "canceled" if v == "true" => cb.error = Some("canceled".into()),
            _ => {}
        }
    }
    Some(cb)
}

/// Model file name in the cache, as Axe-Edit: `<id>-<slug><ext>`.
/// A download and its parse.
pub type Found = Box<(Model, crate::codec::nam::NamModel)>;

/// The downloaded model whose name on the unit is `name` (as `codec::nam` cuts it), from the
/// files `download` left: its TONE3000 entry and its parse. Models downloaded before the
/// entry was written beside them are not found.
pub fn installed(name: &str) -> Option<(Model, crate::codec::nam::NamModel)> {
    let dir = cache_dir()?;
    std::fs::read_dir(&dir).ok()?.flatten().find_map(|e| {
        let p = e.path();
        if p.extension()? != "json" {
            return None;
        }
        let m: Model = serde_json::from_slice(&std::fs::read(&p).ok()?).ok()?;
        let text = std::fs::read_to_string(dir.join(cache_name(&m))).ok()?;
        let nm = crate::codec::nam::parse_a2(&text, &m.name, m.content_hash.as_deref()).ok()?;
        (nm.name() == name.trim()).then_some((m, nm))
    })
}

/// A downloaded copy of `m` is on this computer.
pub fn is_cached(m: &Model) -> bool {
    cache_dir()
        .is_some_and(|d| std::fs::metadata(d.join(cache_name(m))).is_ok_and(|md| md.len() > 0))
}

pub fn cache_name(m: &Model) -> String {
    let mut slug = String::new();
    for c in m.name.to_lowercase().chars() {
        match c {
            'a'..='z' | '0'..='9' | '_' => slug.push(c),
            '-' | ' ' if !slug.ends_with('-') => slug.push('-'),
            _ => {}
        }
    }
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "model" } else { slug };
    let last = m.model_url.split(['?', '#']).next().unwrap_or("");
    let last = last.rsplit('/').next().unwrap_or("");
    let ext = last
        .rfind('.')
        .map(|i| &last[i..])
        .filter(|e| e.len() <= 8 && e[1..].chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or(".nam");
    format!("{}-{slug}{ext}", m.id)
}

/// The bearer token goes to TONE3000's own hosts only, never to another host a
/// `model_url` might name.
fn is_tone3000(url: &str) -> bool {
    let host = url
        .strip_prefix("https://")
        .and_then(|r| r.split(['/', '?', ':']).next())
        .unwrap_or("");
    host == "tone3000.com" || host.ends_with(".tone3000.com")
}

// ---- client ----

pub struct Client {
    path: Option<PathBuf>,
    pub settings: Settings,
    agent: ureq::Agent,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(60)))
        .user_agent("AxeControl")
        .build()
        .into()
}

fn net(e: ureq::Error) -> T3kError {
    T3kError::Network(e.to_string())
}

/// The API's error text: `error_description`, else `error`.
fn error_text(body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    v.get("error_description")
        .or_else(|| v.get("error"))
        .and_then(Value::as_str)
        .unwrap_or(body.get(..200).unwrap_or(body))
        .to_string()
}

fn status_error(what: &'static str, status: u16, body: &str) -> T3kError {
    match status {
        401 => T3kError::SignedOut,
        429 => T3kError::RateLimited,
        _ => T3kError::Http {
            what,
            status,
            msg: error_text(body),
        },
    }
}

#[derive(Deserialize)]
struct Session {
    access_token: String,
    refresh_token: String,
    expires_in: u64,
}

fn tokens_from(body: &str) -> Option<Tokens> {
    let s: Session = serde_json::from_str(body).ok()?;
    Some(Tokens {
        access_token: s.access_token,
        refresh_token: s.refresh_token,
        expires_at: now_ms() + s.expires_in * 1000,
    })
}

impl Client {
    pub fn new(path: Option<PathBuf>) -> Client {
        let settings = path.as_deref().map(load_settings).unwrap_or_default();
        Client {
            path,
            settings,
            agent: agent(),
        }
    }

    pub fn signed_in(&self) -> bool {
        self.settings.tokens.is_some()
    }

    fn save(&self) -> Result<()> {
        match &self.path {
            Some(p) => save_settings(p, &self.settings)
                .map_err(|e| T3kError::Other(format!("could not save {}: {e}", p.display()))),
            None => Ok(()),
        }
    }

    pub fn set_client_id(&mut self, id: String) -> Result<()> {
        if self.settings.client_id != id {
            self.settings.client_id = id;
            self.settings.tokens = None; // tokens belong to the old key
        }
        self.save()
    }

    pub fn sign_out(&mut self) -> Result<()> {
        self.settings.tokens = None;
        self.save()
    }

    fn token_post(&self, what: &'static str, form: &[(&str, &str)]) -> Result<Tokens> {
        let mut r = self
            .agent
            .post(&format!("{BASE}/api/v1/oauth/token"))
            .header("Content-Type", "application/x-www-form-urlencoded")
            .send(query(form))
            .map_err(net)?;
        let status = r.status().as_u16();
        let body = r.body_mut().read_to_string().map_err(net)?;
        if status / 100 != 2 {
            return Err(match status {
                429 => T3kError::RateLimited,
                _ => T3kError::Http {
                    what,
                    status,
                    msg: error_text(&body),
                },
            });
        }
        tokens_from(&body).ok_or(T3kError::Other(format!("{what}: unexpected reply")))
    }

    /// Browser sign-in. With `select`, the user also picks a tone on tone3000.com, whose id
    /// comes back. Waits for the callback until `cancel` or `SIGN_IN_WAIT`.
    /// `opened` gets the page sent to the browser, for the UI to offer again.
    pub fn sign_in(
        &mut self,
        select: bool,
        cancel: &AtomicBool,
        opened: impl FnOnce(&str),
    ) -> Result<Option<u64>> {
        let client_id = self.settings.client_id.trim().to_string();
        if client_id.is_empty() {
            return Err(T3kError::SignIn("no publishable key".into()));
        }
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|_| {
            T3kError::SignIn("Could not open a local port for the sign-in redirect.".into())
        })?;
        let port = listener
            .local_addr()
            .map_err(|e| T3kError::SignIn(e.to_string()))?
            .port();
        let redirect = format!("http://127.0.0.1:{port}/callback");
        let verifier = random_token(32)?;
        let state = random_token(16)?;
        let url = authorize_url(
            &client_id,
            &redirect,
            &pkce_challenge(&verifier),
            &state,
            select,
        );
        opened(&url);
        open_browser(&url).map_err(|_| T3kError::SignIn("Could not open your browser.".into()))?;

        let cb = wait_callback(&listener, cancel)?;
        if cb.state.as_deref() != Some(state.as_str()) {
            return Err(T3kError::SignIn("state_mismatch".into()));
        }
        if let Some(e) = cb.error {
            return Err(T3kError::SignIn(e));
        }
        let code = cb.code.ok_or(T3kError::SignIn("missing_code".into()))?;
        let tokens = self.token_post(
            "Sign-in",
            &[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("code_verifier", &verifier),
                ("redirect_uri", &redirect),
                ("client_id", &client_id),
            ],
        )?;
        self.settings.tokens = Some(tokens);
        self.save()?;
        Ok(cb.tone_id)
    }

    fn refresh(&mut self) -> Result<()> {
        let Some(rt) = self
            .settings
            .tokens
            .as_ref()
            .map(|t| t.refresh_token.clone())
        else {
            return Err(T3kError::SignedOut);
        };
        let client_id = self.settings.client_id.clone();
        match self.token_post(
            "Token refresh",
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", &rt),
                ("client_id", &client_id),
            ],
        ) {
            Ok(t) => {
                self.settings.tokens = Some(t);
                self.save()
            }
            Err(T3kError::RateLimited) => Err(T3kError::RateLimited),
            Err(T3kError::Network(e)) => Err(T3kError::Network(e)),
            Err(_) => {
                let _ = self.sign_out();
                Err(T3kError::SignedOut)
            }
        }
    }

    fn token(&mut self, force: bool) -> Result<String> {
        let t = self.settings.tokens.as_ref().ok_or(T3kError::SignedOut)?;
        if force || t.expires_at < now_ms() + REFRESH_MARGIN_MS {
            self.refresh()?;
        }
        Ok(self
            .settings
            .tokens
            .as_ref()
            .ok_or(T3kError::SignedOut)?
            .access_token
            .clone())
    }

    /// GET with the bearer token (TONE3000 hosts only); one refresh and retry on 401.
    fn get_bytes(&mut self, what: &'static str, url: &str) -> Result<Vec<u8>> {
        let authed = is_tone3000(url);
        for attempt in 0..2 {
            let mut req = self.agent.get(url).header("Accept", "application/json");
            if authed {
                let t = self.token(attempt == 1)?;
                req = req.header("Authorization", &format!("Bearer {t}"));
            }
            let mut r = req.call().map_err(net)?;
            let status = r.status().as_u16();
            if let Some(d) = r.headers().get("X-Tone3000-Deprecations") {
                eprintln!("[TONE3000] Deprecated API usage on {url}: {d:?}");
            }
            let body = r
                .body_mut()
                .with_config()
                .limit(64 * 1024 * 1024)
                .read_to_vec()
                .map_err(net)?;
            if status == 401 && authed && attempt == 0 {
                continue;
            }
            if status / 100 != 2 {
                return Err(status_error(what, status, &String::from_utf8_lossy(&body)));
            }
            return Ok(body);
        }
        Err(T3kError::SignedOut)
    }

    fn get_json<T: serde::de::DeserializeOwned>(
        &mut self,
        what: &'static str,
        path: &str,
    ) -> Result<T> {
        let body = self.get_bytes(what, &format!("{BASE}{path}"))?;
        serde_json::from_slice(&body).map_err(|e| T3kError::Other(format!("{what}: {e}")))
    }

    pub fn user(&mut self) -> Result<User> {
        self.get_json("Account", "/api/v1/user")
    }

    pub fn tones(&mut self, list: List, page: u32) -> Result<Vec<Tone>> {
        let q = query(&[
            ("page", &page.to_string()),
            ("page_size", &PAGE_SIZE.to_string()),
        ]);
        let tones: Page<Tone> = self.get_json(list.label(), &format!("{}?{q}", list.path()))?;
        // NAM A2 only: what the NAM blocks run.
        Ok(tones
            .data
            .into_iter()
            .filter(|t| t.format == "nam")
            .collect())
    }

    pub fn tone(&mut self, id: u64) -> Result<Tone> {
        self.get_json("Tone", &format!("/api/v1/tones/{id}?architecture=2"))
    }

    pub fn models(&mut self, tone: u64) -> Result<Vec<Model>> {
        let q = query(&[
            ("tone_id", &tone.to_string()),
            ("architecture", "2"),
            ("page_size", "100"),
        ]);
        let p: Page<Model> = self.get_json("Models", &format!("/api/v1/models?{q}"))?;
        Ok(p.data)
    }

    /// The model file in the cache, downloaded unless already there.
    pub fn download(&mut self, m: &Model) -> Result<PathBuf> {
        let dir = cache_dir().ok_or(T3kError::Other("no cache directory".into()))?;
        let path = dir.join(cache_name(m));
        // Next to the file, what it is: `installed` finds it again by its name.
        let _ = serde_json::to_vec(m).map(|j| std::fs::write(path.with_extension("json"), j));
        if std::fs::metadata(&path).is_ok_and(|md| md.len() > 0) {
            return Ok(path);
        }
        if !m.model_url.starts_with("https://") {
            return Err(T3kError::Other("model URL is not https".into()));
        }
        let body = self.get_bytes("Model download", &m.model_url)?;
        let err =
            |e: std::io::Error| T3kError::Other(format!("Could not write {}: {e}", path.display()));
        std::fs::create_dir_all(&dir).map_err(err)?;
        let tmp = path.with_extension("part");
        std::fs::write(&tmp, &body).map_err(err)?;
        std::fs::rename(&tmp, &path).map_err(err)?;
        Ok(path)
    }
}

fn open_browser(url: &str) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    let mut cmd = std::process::Command::new("open");
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut cmd = std::process::Command::new("xdg-open");
    cmd.arg(url).spawn().map(drop)
}

const DONE_PAGE: &str = "<!doctype html><html><head><meta charset=\"utf-8\"><title>AxeControl</title></head>\
<body style=\"background:#0d0f12;color:#ddd;font-family:sans-serif;text-align:center;padding-top:15%\">\
<h2>You're all set</h2><p>You can close this tab and return to AxeControl.</p></body></html>";

/// One `GET /callback` on the loopback listener; anything else gets a 404.
fn wait_callback(listener: &TcpListener, cancel: &AtomicBool) -> Result<Callback> {
    listener
        .set_nonblocking(true)
        .map_err(|e| T3kError::SignIn(e.to_string()))?;
    let deadline = Instant::now() + SIGN_IN_WAIT;
    while Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            return Err(T3kError::SignIn("canceled".into()));
        }
        match listener.accept() {
            Ok((s, _)) => {
                if let Some(cb) = serve(s) {
                    return Ok(cb);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(T3kError::SignIn(e.to_string())),
        }
    }
    Err(T3kError::SignIn("timed out waiting for the browser".into()))
}

fn serve(mut s: TcpStream) -> Option<Callback> {
    let _ = s.set_nonblocking(false);
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = s.read(&mut chunk).ok().filter(|&n| n > 0)?;
        buf.extend(&chunk[..n]);
        if buf.len() > MAX_REQUEST {
            return None;
        }
    }
    let cb = parse_callback(&String::from_utf8_lossy(&buf));
    let reply = match cb {
        Some(_) => format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\n\
             Connection: close\r\nContent-Length: {}\r\n\r\n{DONE_PAGE}",
            DONE_PAGE.len()
        ),
        None => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
    };
    let _ = s.write_all(reply.as_bytes());
    cb
}

// ---- worker thread ----

pub enum T3kCommand {
    SetClientId(String),
    /// Browser sign-in; with `select`, also pick a tone there.
    SignIn {
        select: bool,
    },
    SignOut,
    List(List),
    /// A tone and its A2 models.
    Open(u64),
    /// Look up the model a NAM slot holds, by name, among the downloads.
    Identify(String),
    /// Download a model and parse it as NAM A2.
    Download(Model),
}

#[derive(Debug)]
pub enum T3kEvent {
    /// Stored settings at start, or after a change: publishable key set, signed in.
    State {
        client_id: String,
        signed_in: bool,
    },
    User(User),
    Tones(List, Vec<Tone>),
    Tone(Tone, Vec<Model>),
    /// A downloaded model: its file and the parse (or why it is not usable).
    Model {
        model: Model,
        path: PathBuf,
        parsed: std::result::Result<Box<crate::codec::nam::NamModel>, String>,
    },
    Busy(Option<String>),
    /// What `Identify` found for this name.
    Installed(String, Option<Found>),
    /// The sign-in page just opened in the browser.
    SignInUrl(String),
    Error(String),
}

/// The client thread. `cancel` aborts a sign-in waiting for the browser.
pub fn spawn(
    repaint: impl Fn() + Send + 'static,
) -> (Sender<T3kCommand>, Receiver<T3kEvent>, Arc<AtomicBool>) {
    let (ctx, crx) = channel::<T3kCommand>();
    let (etx, erx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    std::thread::Builder::new()
        .name("tone3000".into())
        .spawn(move || {
            let mut c = Client::new(settings_path());
            let emit = |e: T3kEvent| {
                let _ = etx.send(e);
                repaint();
            };
            let state = |c: &Client| T3kEvent::State {
                client_id: c.settings.client_id.clone(),
                signed_in: c.signed_in(),
            };
            emit(state(&c));
            if c.signed_in()
                && let Ok(u) = c.user()
            {
                emit(T3kEvent::User(u));
            }
            for cmd in crx {
                let busy = match &cmd {
                    T3kCommand::SignIn { .. } => Some("Waiting for the browser sign-in..."),
                    T3kCommand::List(_) | T3kCommand::Open(_) => Some("Loading..."),
                    T3kCommand::Download(_) => Some("Downloading from TONE3000..."),
                    _ => None,
                };
                emit(T3kEvent::Busy(busy.map(String::from)));
                let r: Result<()> = (|| match cmd {
                    T3kCommand::SetClientId(id) => {
                        c.set_client_id(id)?;
                        emit(state(&c));
                        Ok(())
                    }
                    // A plain sign-in queued behind one that worked: nothing to do.
                    T3kCommand::SignIn { select: false } if c.signed_in() => Ok(()),
                    T3kCommand::SignIn { select } => {
                        flag.store(false, Ordering::Relaxed);
                        let picked =
                            c.sign_in(select, &flag, |u| emit(T3kEvent::SignInUrl(u.into())));
                        emit(state(&c));
                        let picked = picked?;
                        emit(T3kEvent::User(c.user()?));
                        if let Some(id) = picked {
                            let tone = c.tone(id)?;
                            let models = c.models(id)?;
                            emit(T3kEvent::Tone(tone, models));
                        }
                        Ok(())
                    }
                    T3kCommand::SignOut => {
                        c.sign_out()?;
                        emit(state(&c));
                        Ok(())
                    }
                    T3kCommand::List(l) => {
                        let t = c.tones(l, 1)?;
                        emit(T3kEvent::Tones(l, t));
                        Ok(())
                    }
                    T3kCommand::Open(id) => {
                        let tone = c.tone(id)?;
                        let models = c.models(id)?;
                        emit(T3kEvent::Tone(tone, models));
                        Ok(())
                    }
                    T3kCommand::Identify(name) => {
                        let found = installed(&name).map(Box::new);
                        emit(T3kEvent::Installed(name, found));
                        Ok(())
                    }
                    T3kCommand::Download(m) => {
                        let path = c.download(&m)?;
                        let parsed = std::fs::read_to_string(&path)
                            .map_err(|e| e.to_string())
                            .and_then(|s| {
                                crate::codec::nam::parse_a2(&s, &m.name, m.content_hash.as_deref())
                                    .map(Box::new)
                                    .map_err(|e| e.to_string())
                            });
                        emit(T3kEvent::Model {
                            model: m,
                            path,
                            parsed,
                        });
                        Ok(())
                    }
                })();
                emit(T3kEvent::Busy(None));
                // The user's own Cancel is not an error.
                if let Err(e) = r
                    && e != T3kError::SignIn("canceled".into())
                {
                    if e == T3kError::SignedOut {
                        emit(state(&c));
                    }
                    emit(T3kEvent::Error(e.to_string()));
                }
            }
        })
        .expect("spawn the tone3000 thread");
    (ctx, erx, cancel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_matches_rfc_7636() {
        // RFC 7636 appendix B
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_eq!(b64url(b""), "");
        assert_eq!(b64url(b"f"), "Zg");
        assert_eq!(b64url(b"fo"), "Zm8");
        assert_eq!(b64url(b"foo"), "Zm9v");
        assert_eq!(b64url(&[0xfb, 0xff]), "-_8");
        assert_eq!(random_token(32).unwrap().len(), 43);
    }

    #[test]
    fn authorize_url_carries_the_select_flow() {
        let u = authorize_url(
            "t3k_pub_x",
            "http://127.0.0.1:5000/callback",
            "ch",
            "st",
            true,
        );
        assert!(
            u.starts_with("https://www.tone3000.com/api/v1/oauth/authorize?client_id=t3k_pub_x&")
        );
        assert!(u.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A5000%2Fcallback"));
        assert!(u.contains("&code_challenge_method=S256&state=st"));
        assert!(u.contains("&prompt=select_tone&format=nam&architecture=2"));
        let plain = authorize_url("k", "r", "c", "s", false);
        assert!(!plain.contains("prompt"));
    }

    #[test]
    fn callback_takes_code_state_and_tone() {
        let cb = parse_callback(
            "GET /callback?code=a%2Bb&state=x+y&tone_id=42 HTTP/1.1\r\nHost: x\r\n\r\n",
        )
        .unwrap();
        assert_eq!(cb.code.as_deref(), Some("a+b"));
        assert_eq!(cb.state.as_deref(), Some("x y"));
        assert_eq!(cb.tone_id, Some(42));
        assert_eq!(parse_callback("GET /favicon.ico HTTP/1.1\r\n\r\n"), None);
        assert_eq!(parse_callback("POST /callback HTTP/1.1\r\n\r\n"), None);
        let c = parse_callback("GET /callback?canceled=true&state=s HTTP/1.1").unwrap();
        assert_eq!(c.error.as_deref(), Some("canceled"));
        assert_eq!(pct_decode("%zz%4"), "%zz%4", "bad escapes kept");
    }

    #[test]
    fn the_loopback_server_answers_once() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.write_all(b"GET /nope HTTP/1.1\r\n\r\n").unwrap();
            let mut r = String::new();
            s.read_to_string(&mut r).unwrap();
            assert!(r.starts_with("HTTP/1.1 404"));
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.write_all(b"GET /callback?code=c&state=s HTTP/1.1\r\n\r\n")
                .unwrap();
            let mut r = String::new();
            s.read_to_string(&mut r).unwrap();
            assert!(r.starts_with("HTTP/1.1 200") && r.contains("all set"));
        });
        let cb = wait_callback(&l, &AtomicBool::new(false)).unwrap();
        assert_eq!(cb.code.as_deref(), Some("c"));
        t.join().unwrap();
        assert!(wait_callback(&l, &AtomicBool::new(true)).is_err(), "cancel");
    }

    #[test]
    fn cache_names_follow_the_editor() {
        let m = |name: &str, url: &str| Model {
            id: 7,
            name: name.into(),
            model_url: url.into(),
            ..Default::default()
        };
        assert_eq!(
            cache_name(&m("Clean -- Channel!", "https://x/a/b.nam?sig=1")),
            "7-clean-channel.nam"
        );
        assert_eq!(cache_name(&m("ééé", "https://x/dl")), "7-model.nam");
        assert_eq!(
            cache_name(&m(" Lead_2 ", "https://x/f.json")),
            "7-lead_2.json"
        );
    }

    #[test]
    fn the_token_stays_on_tone3000() {
        assert!(is_tone3000(
            "https://www.tone3000.com/api/v1/models/1/download"
        ));
        assert!(is_tone3000("https://tone3000.com/x"));
        assert!(!is_tone3000("https://cdn.example.com/x.nam"));
        assert!(!is_tone3000("https://tone3000.com.evil.net/x"));
        assert!(!is_tone3000("http://www.tone3000.com/x"));
    }

    #[test]
    fn api_json_reads_into_types() {
        let t: Page<Tone> = serde_json::from_str(
            r#"{"data":[{"id":121614,"title":"Jubilee","gear":"amp-cab","format":"nam",
            "user":{"id":"u","username":"amalgamaudio","display_name":null},"a2_models_count":1,
            "images":null,"extra":1}],"page":1,"total":1}"#,
        )
        .unwrap();
        assert_eq!(t.data[0].user.shown(), "amalgamaudio");
        assert_eq!(gear_label(&t.data[0].gear), "Amp + Cab");
        let tok = tokens_from(
            r#"{"access_token":"a","refresh_token":"r","expires_in":3600,"token_type":"bearer"}"#,
        )
        .unwrap();
        assert!(tok.expires_at > now_ms() + 3_500_000);
        assert_eq!(
            error_text(r#"{"error":"invalid_grant","error_description":"expired"}"#),
            "expired"
        );
    }

    #[test]
    fn settings_are_private_and_round_trip() {
        let dir = std::env::temp_dir().join(format!("axecontrol-t3k-{}", std::process::id()));
        let p = dir.join("tone3000.json");
        let s = Settings {
            client_id: "t3k_pub_x".into(),
            tokens: Some(Tokens {
                access_token: "a".into(),
                refresh_token: "r".into(),
                expires_at: 5,
            }),
        };
        save_settings(&p, &s).unwrap();
        assert_eq!(load_settings(&p), s);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let mut c = Client {
            path: Some(p.clone()),
            settings: s,
            agent: agent(),
        };
        c.set_client_id("t3k_pub_y".into()).unwrap();
        assert_eq!(load_settings(&p).tokens, None, "a new key drops the tokens");
        let _ = std::fs::remove_dir_all(dir);
    }
}
