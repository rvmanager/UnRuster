//! The shapes FIELD_REPORTS 2026-12-06 #2, #5, #6, #12 and #13 reported as
//! gating error swallows, beside real swallows that must keep gating.

use std::collections::HashMap;

pub enum CredentialError {
    Missing(String),
    Unreadable(String),
}

pub struct Session {
    pub ended_at: Option<u64>,
}

pub struct Config;

impl Config {
    fn defaults() -> Self {
        Config
    }

    // #12: the error went to the caller with `?`; `None` is the absent row.
    pub fn load(path: &str) -> std::io::Result<Self> {
        Ok(read_config(path)?.unwrap_or_else(Self::defaults))
    }
}

fn read_config(path: &str) -> std::io::Result<Option<Config>> {
    std::fs::read_to_string(path).map(|_| None)
}

// #2: the arm returns an error; only the cause is replaced.
pub fn load_from(name: &str) -> Result<String, CredentialError> {
    let raw = match std::fs::read_to_string(name) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(CredentialError::Missing(name.to_owned()));
        }
        Err(_) => return Err(CredentialError::Unreadable(name.to_owned())),
    };
    Ok(raw)
}

// #5: both branches are map lookups.
pub fn param(query: &HashMap<String, String>, tracked: bool, k: &str) -> String {
    if tracked { query.get(k) } else { query.get(k) }
        .cloned()
        .unwrap_or_default()
}

fn shift_day(iso: &str, days: i64) -> Option<String> {
    let n: i64 = iso.parse().ok()?;
    Some((n + days).to_string())
}

// #6: a local nullary closure as the fallback, over a crate fn returning Option.
pub fn stepper(current: String) -> String {
    let value = move || current.clone();
    let next = move || shift_day(&value(), 1).unwrap_or_else(value);
    next()
}

// #12: an optional parameter, an optional field, a fallback after a handled one.
pub fn mint(content_id: Option<&u64>, session: &Session, names: &HashMap<u64, String>) -> (u64, u64, String) {
    let id = content_id.copied().unwrap_or_else(fresh_id);
    let end = session.ended_at.unwrap_or_else(clock);
    let name = lookup(names, id)
        .unwrap_or_else(|e| {
            eprintln!("lookup: {e}");
            None
        })
        .map(|n| n.to_uppercase())
        .unwrap_or_default();
    (id, end, name)
}

fn fresh_id() -> u64 {
    7
}

fn clock() -> u64 {
    0
}

fn lookup(names: &HashMap<u64, String>, id: u64) -> Result<Option<String>, String> {
    Ok(names.get(&id).cloned())
}

// #13: `?` propagates; `let _` drops only the success value.
pub fn ensure(path: &str) -> std::io::Result<()> {
    let _ = std::fs::read_to_string(path).map_err(|e| {
        eprintln!("ensure: {e}");
        e
    })?;
    Ok(())
}

// Controls: these still swallow, and must still gate.
pub fn controls(path: &str, fallback: &str) -> String {
    let _ = std::fs::remove_file(path);
    match std::fs::write(path, b"x") {
        Ok(()) => {}
        Err(_) => {}
    }
    std::fs::read_to_string(path).unwrap_or_else(|_| fallback.to_string())
}

// #16: the fallback exits; `.expect()` with a message of its own.
fn fail(message: &str) -> ! {
    eprintln!("app: {message}");
    std::process::exit(1)
}

pub fn startup(addr: &str) -> String {
    let a = std::fs::read_to_string(addr).unwrap_or_else(|e| fail(&format!("read {addr}: {e}")));
    let b = std::fs::read_to_string(addr).unwrap_or_else(|_| fail("read failed"));
    let c = std::fs::read_to_string(addr).unwrap_or_else(|_| std::process::exit(2));
    a + &b + &c
}

// #17: a memo of route params is in memory; `.get()` on it is no I/O.
pub fn invite_token() -> String {
    let params = use_params::<InviteParams>();
    params.get().ok().and_then(|p| p.token).unwrap_or_default()
}

pub struct InviteParams {
    pub token: Option<String>,
}

// #29: a poisoned lock recovered by name.
pub struct Found {
    seen: std::sync::Mutex<Vec<u32>>,
}

impl Found {
    pub fn add(&self, n: u32) {
        self.seen.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(n);
    }
}

// #30: `Uri::query()` is an accessor, not a database query.
pub fn route(uri: &Uri) -> String {
    uri.query().unwrap_or_default().to_owned()
}

pub struct Uri;
impl Uri {
    pub fn query(&self) -> Option<&str> {
        None
    }
}

// #31: the I/O error went to the caller with `?`; the field is absence.
pub struct Answers {
    pub draft: Option<String>,
}

pub fn said(path: &str) -> std::io::Result<String> {
    Ok(answers(path)?.draft.map(|d| d.to_uppercase()).unwrap_or_default())
}

fn answers(path: &str) -> std::io::Result<Answers> {
    std::fs::read_to_string(path).map(|d| Answers { draft: Some(d) })
}

// #34: let-else on `Ok` drops the error like `if let Ok` (a control, gating).
pub fn gather(paths: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for p in paths {
        let Ok(text) = std::fs::read_to_string(p) else {
            continue;
        };
        out.push(text);
    }
    out
}

// #36: a let-else on a workspace fn named `read` that only checks a message
// already in hand against a table. Its name says I/O; its body says decode.
pub mod starts {
    pub struct Start {
        pub code: u32,
    }

    const KNOWN: &[(u32, &str)] = &[(1, "ground"), (2, "rooftop")];

    pub fn read(start: &Start) -> Result<&'static str, String> {
        KNOWN
            .iter()
            .find(|(code, _)| *code == start.code)
            .map(|(_, name)| *name)
            .ok_or_else(|| format!("unknown start {}", start.code))
    }
}

pub fn chosen(start: &starts::Start) -> Vec<&'static str> {
    let Ok(r) = starts::read(start) else {
        return Vec::new();
    };
    vec![r]
}

// #36's controls: a workspace `read` that reaches the disk through a helper,
// and one that is async, are still I/O.
pub mod disk {
    pub fn read(path: &str) -> Result<String, String> {
        slurp(path)
    }

    fn slurp(path: &str) -> Result<String, String> {
        std::fs::read_to_string(path).map_err(|e| e.to_string())
    }
}

pub mod remote {
    pub async fn read(url: &str) -> Result<String, String> {
        Ok(url.to_owned())
    }
}

pub fn shown(path: &str) -> String {
    let Ok(text) = disk::read(path) else {
        return String::new();
    };
    text
}

pub async fn fetched(url: &str) -> String {
    let Ok(text) = remote::read(url).await else {
        return String::new();
    };
    text
}

// #40: a map lookup among a sync call's arguments is not what failed.
pub struct Request;

pub fn bearer(message: String, token: &str) -> Result<Request, String> {
    if token.is_empty() {
        return Err(message);
    }
    Ok(Request)
}

pub fn plain_bearer(token: &str) -> Option<Request> {
    let Ok(request) = bearer("x".to_owned(), token) else {
        return None;
    };
    Some(request)
}

pub fn bearer_with_map_get(q: &HashMap<String, String>, token: &str) -> Option<Request> {
    let Ok(request) = bearer(q.get("why").cloned().unwrap_or_default(), token) else {
        return None;
    };
    Some(request)
}

// #41: a fallback closure resolved in its own fn, after the parameter it
// shadows; and a fn whose parameter of the same name is not shadowed.
pub fn stepped_local(day: String, min: String) -> String {
    let value = move || day.clone();
    let prev = move || shift_day(&value(), -1).filter(|p| *p >= min);
    prev().unwrap_or_else(value)
}

pub fn stepped_shadowing(value: String, min: String) -> String {
    let value = move || value.clone();
    let prev = move || shift_day(&value(), -1).filter(|p| *p >= min);
    prev().unwrap_or_else(value)
}

// #42: a fallback that takes the error apart in its parameter is built from
// the error, like one that reads a field of it.
pub struct Res;

pub fn try_new(s: String) -> Result<Res, (Res, Vec<String>)> {
    if s.is_empty() {
        return Err((Res, vec![s]));
    }
    Ok(Res)
}

pub fn parsed_by_pattern(s: String) -> Res {
    try_new(s).unwrap_or_else(|(r, _)| r)
}

pub fn parsed_by_field(s: String) -> Res {
    try_new(s).unwrap_or_else(|e| e.0)
}

// #46: a local closure named `get` that is a `find`: an absent attribute is
// an `Option`'s `None`, not an error, let alone I/O.
pub struct Attr {
    pub name: String,
    pub value: String,
}

pub fn rels(attrs: &[Attr]) -> Vec<String> {
    let get = |n: &str| attrs.iter().find(|a| a.name == n);
    get("rel")
        .map(|r| r.value.split_ascii_whitespace().map(str::to_string).collect())
        .unwrap_or_default()
}

// #51: an `extern "C"` fn can only say it failed by what it returns.
pub struct Session;

fn read_path(p: *const u8) -> Result<u64, i32> {
    if p.is_null() {
        return Err(-1);
    }
    match std::fs::metadata("/") {
        Ok(m) => Ok(m.len()),
        Err(e) => Err(e.raw_os_error().unwrap_or(-1)),
    }
}

/// # Safety
/// `path` is null or a NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn session_open(path: *const u8) -> *mut Session {
    let Ok(_path) = read_path(path) else {
        return std::ptr::null_mut();
    };
    Box::into_raw(Box::new(Session))
}

pub const ERR_NULL: i32 = -1;

/// # Safety
/// `path` is null or a NUL-terminated string.
#[no_mangle]
pub unsafe extern "C" fn session_check(path: *const u8) -> i32 {
    let Ok(_path) = read_path(path) else {
        return ERR_NULL;
    };
    0
}

// The same shape outside an extern fn still drops the error.
pub fn session_open_rust(path: *const u8) -> Option<Session> {
    let Ok(_path) = read_path(path) else {
        return None;
    };
    Some(Session)
}

// #62: a fallback whose body is `Err(…)` turns the timeout into the error the
// next line logs; the failure is converted, not swallowed.
pub struct Elapsed;

pub fn timeout(r: std::io::Result<()>) -> Result<std::io::Result<()>, Elapsed> {
    Ok(r)
}

pub fn cancel(r: std::io::Result<()>) {
    if let Err(e) = timeout(r).unwrap_or_else(|_| Err(std::io::Error::from(std::io::ErrorKind::TimedOut))) {
        eprintln!("a cancel request did not arrive: {e}");
    }
}

pub fn next_reply(
    r: Result<Option<std::io::Result<u8>>, Elapsed>,
) -> Option<std::io::Result<u8>> {
    r.unwrap_or_else(|_| Some(Err(std::io::Error::other("late"))))
}

/// FIELD_REPORTS 2026-12-08 #60 and #61: a wire decoder over bytes in hand.
pub mod wire {
    pub struct Malformed;

    pub struct Cursor<'a> {
        pub rest: &'a [u8],
    }

    pub trait Item: Sized + Copy {
        fn read(c: &mut Cursor<'_>) -> Result<Self, Malformed>;
    }

    impl Item for u8 {
        fn read(c: &mut Cursor<'_>) -> Result<u8, Malformed> {
            let (h, t) = c.rest.split_first().ok_or(Malformed)?;
            c.rest = t;
            Ok(*h)
        }
    }

    pub struct Iter<'a, T> {
        pub cursor: Cursor<'a>,
        pub kind: std::marker::PhantomData<T>,
    }

    impl<'a, T: Item> Iterator for Iter<'a, T> {
        type Item = T;
        /// #60: the second pass over bytes already decoded once.
        fn next(&mut self) -> Option<T> {
            T::read(&mut self.cursor).ok()
        }
    }

    pub struct Attrs<'a> {
        pub rest: &'a [u8],
    }

    impl<'a> Attrs<'a> {
        /// The next attribute, which must be `attr`.
        pub fn expect(&mut self, attr: u8) -> Result<&'a [u8], Malformed> {
            match self.rest.split_first() {
                Some((a, t)) if *a == attr => Ok(t),
                _ => Err(Malformed),
            }
        }
    }

    /// #61 (a): `Attrs::expect`, not `Option::expect`.
    pub fn nonce(attrs: &mut Attrs<'_>) -> Result<usize, Malformed> {
        let n = attrs.expect(b'r').map_err(|_| Malformed)?;
        Ok(n.len())
    }

    /// #61 (b): the failure becomes a panic, which `panics` reports.
    pub fn key_len(key: &[u8]) -> usize {
        match std::str::from_utf8(key) {
            Ok(s) => s.len(),
            Err(_) => unreachable!("checked by the caller"),
        }
    }
}

/// FIELD_REPORTS 2026-12-08 #65: glibc `glob` without `GLOB_ERR` skips a
/// directory it cannot open; the pattern matches fewer paths.
pub fn glob_nosort(dirs: &[std::path::PathBuf], suffix: &str) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().ends_with(suffix) {
                out.push(entry.path());
            }
        }
    }
    out
}

/// FIELD_REPORTS 2026-12-08 #67: `unlink(path)` after a failed cache write;
/// the write's error is the one reported.
fn unlink(path: &str) {
    let _ = std::fs::remove_file(path);
}

pub fn write_cache(tmp: &str, rc: i32) -> Result<(), String> {
    if rc != 0 {
        let msg = format!("While writing cache {tmp} write failed: {rc}");
        unlink(tmp);
        return Err(msg);
    }
    if rc > 100 {
        let _ = std::fs::remove_file(tmp);
        return Err("too large".into());
    }
    let fail = |e: String, writer_failed: bool| {
        if writer_failed {
            unlink(tmp);
        }
        e
    };
    if rc < 0 {
        return Err(fail("negative".into(), true));
    }
    Ok(())
}

/// Still a swallow: the removal is the work, and nothing reports it.
pub fn forget(tmp: &str) {
    let _ = std::fs::remove_file(tmp);
}

/// FIELD_REPORTS 2026-12-08 #68: `Ok(false)` when the cache is missing; an
/// error only when a cache whose header matched cannot be read.
pub fn try_to_use_cached_solvfile(path: &str) -> Result<bool, String> {
    let Ok(fp) = std::fs::File::open(path) else {
        return Ok(false);
    };
    fp.sync_all().map_err(|e| e.to_string())?;
    Ok(true)
}

/// Still a swallow: no name says the file may be absent.
pub fn load_settings(path: &str) -> Result<bool, String> {
    let Ok(fp) = std::fs::File::open(path) else {
        return Ok(false);
    };
    drop(fp);
    Ok(true)
}

/// FIELD_REPORTS 2026-12-09 #70: the three other shapes a translation of
/// `if ((dir = opendir(p)))` takes; an optional directory has no entries.
pub fn modules_in(path: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    if let Ok(dir) = std::fs::read_dir(path) {
        for ent in dir.flatten() {
            out.push(ent.path());
        }
    }
    out
}

pub fn add_defaults_from_disk(dir: &std::path::Path, into: &mut Vec<String>) -> Result<(), String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    for ent in entries.flatten() {
        into.push(ent.file_name().to_string_lossy().into_owned());
    }
    Ok(())
}

pub fn yaml_filenames(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    names.sort();
    names
}

/// FIELD_REPORTS 2026-12-09 #74: a C function called through its crate's
/// path is not a call of the workspace's own `unlink` above; #67's rule still
/// holds for it.
pub fn tmpfile(buf: &mut [u8]) -> i32 {
    let fd = unsafe { libc::mkstemp(buf.as_mut_ptr().cast()) };
    unsafe { libc::unlink(buf.as_ptr().cast()) };
    fd
}

/// FIELD_REPORTS 2026-12-09 #76: a temporary directory removed when its
/// guard drops, and a target cleared for a create or rename that reports
/// its own failure.
pub struct TmpGuard(String);
impl Drop for TmpGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn remove_any(path: &std::path::Path) {
    if path.is_dir() {
        let _ = std::fs::remove_dir_all(path);
    } else {
        let _ = std::fs::remove_file(path);
    }
}

pub fn replace_repo(repodir: &str, tmp: &std::path::Path, dest: &std::path::Path) -> Result<(), String> {
    remove_any(std::path::Path::new(repodir));
    std::fs::create_dir_all(repodir).map_err(|e| format!("Cannot create directory: {e}"))?;
    for entry in std::fs::read_dir(tmp).map_err(|e| e.to_string())?.flatten() {
        let target = dest.join(entry.file_name());
        if target.symlink_metadata().is_ok() {
            remove_any(&target);
        }
        let temp = tmp.join(entry.file_name());
        std::fs::rename(&temp, &target).map_err(|e| format!("Cannot rename: {e}"))?;
    }
    Ok(())
}

/// FIELD_REPORTS 2026-12-09 #77: returning 0 is how a write callback tells
/// curl the write failed.
pub unsafe extern "C" fn write_cb(ptr: *mut u8, size: usize, nmemb: usize, data: *mut Xfer) -> usize {
    let xfer = unsafe { &mut *data };
    let bytes = unsafe { std::slice::from_raw_parts(ptr, size * nmemb) };
    match xfer.file.write_all(bytes) {
        Ok(()) => nmemb,
        Err(_) => 0,
    }
}

/// FIELD_REPORTS 2026-12-09 #78: a missing cookie is read as absent by a
/// fn that takes an `Option`, which keeps the defaults.
fn read_cookie(text: Option<&str>, values: &mut [i64; 3]) {
    if let Some(t) = text {
        values[0] = t.len() as i64;
    }
}

pub fn countme_flag(fname: &str) -> [i64; 3] {
    let mut values = [0; 3];
    read_cookie(std::fs::read_to_string(fname).ok().as_deref(), &mut values);
    values
}

/// FIELD_REPORTS 2026-12-09 #79: a progress meter's terminal output, as
/// `writeln!(stdout)` is.
pub fn message(to_stdout: bool, msg: &str) {
    let _ = if to_stdout {
        let mut out = std::io::stdout().lock();
        out.write_all(msg.as_bytes()).and_then(|()| out.flush())
    } else {
        let mut err = std::io::stderr().lock();
        err.write_all(msg.as_bytes()).and_then(|()| err.flush())
    };
}

pub struct Xfer {
    file: std::fs::File,
}

/// FIELD_REPORTS 2026-12-09 #81: a prompt written through a bound lock.
pub fn ucd_input(msg: &str) -> String {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(msg.as_bytes());
    let _ = out.flush();
    drop(out);
    String::new()
}

/// FIELD_REPORTS 2026-12-09 #82: a removal helper whose only caller clears
/// the way for a retry, and the unlink of a just-made `mkstemp` file.
fn clear_repodata(path: &std::path::Path) {
    if path.is_dir() {
        let _ = std::fs::remove_dir_all(path);
    } else {
        let _ = std::fs::remove_file(path);
    }
}

pub fn fetch_with_keys(dest: &std::path::Path) -> Result<u32, String> {
    let mut imported = false;
    loop {
        match fetch_once(dest) {
            Ok(n) => return Ok(n),
            Err(Fetch::BadGpg) if !imported => {
                imported = true;
                import_keys()?;
                clear_repodata(&dest.join("repodata"));
            }
            Err(e) => return Err(format!("{e:?}")),
        }
    }
}

pub fn key_file() -> i32 {
    let mut template = *b"/tmp/repokey.XXXXXX\0";
    let fd = unsafe { libc::mkstemp(template.as_mut_ptr().cast()) };
    let name = String::from_utf8_lossy(&template[..template.len() - 1]).into_owned();
    let _ = std::fs::remove_file(&name);
    fd
}

/// The audit login uid from `/proc/self/loginuid`, else the process id.
pub fn login_uid() -> u32 {
    std::fs::read_to_string("/proc/self/loginuid")
        .ok()
        .and_then(|data| data.trim().parse::<u32>().ok())
        .unwrap_or_else(std::process::id)
}

pub fn login_uid_undocumented() -> u32 {
    std::fs::read_to_string("/proc/self/loginuid")
        .ok()
        .and_then(|data| data.trim().parse::<u32>().ok())
        .unwrap_or_else(std::process::id)
}

/// Whether the sync file matches, by its stamp when there is one, else by size.
pub fn sync_matches(stamp: Option<u64>) -> bool {
    let seen = std::fs::read_to_string("/var/sync")
        .ok()
        .and_then(|d| d.trim().parse::<u64>().ok())
        .unwrap_or_else(|| u64::from(std::process::id()));
    stamp == Some(seen)
}
