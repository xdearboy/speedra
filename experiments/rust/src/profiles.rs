//! Separate local-only profile store. Profile operations never launch a process.
use serde::{Deserialize, Serialize};
use std::{
    env,
    error::Error,
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const MAX_BYTES: usize = 128 * 1024;
const MAX_PROFILES: usize = 64;
const VERSION: u32 = 1;
type Result<T> = std::result::Result<T, Box<dyn Error>>;
const USAGE: &str = "Profile commands: --profiles [--profile-file FILE] list | save PORT NAME | select PORT | import-preview V1_FILE | import-apply V1_FILE";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Platform {
    Linux,
    Mac,
    Windows,
}
impl Platform {
    fn current() -> Result<Self> {
        if cfg!(target_os = "linux") {
            Ok(Self::Linux)
        } else if cfg!(target_os = "macos") {
            Ok(Self::Mac)
        } else if cfg!(target_os = "windows") {
            Ok(Self::Windows)
        } else {
            Err("unsupported default profile directory; use --profile-file".into())
        }
    }
}

fn resolve_path(
    platform: Platform,
    mut get: impl FnMut(&str) -> Option<OsString>,
) -> Result<PathBuf> {
    let mut absolute = |key| get(key).map(PathBuf::from).filter(|p| p.is_absolute());
    let root = match platform {
        Platform::Linux => {
            absolute("XDG_CONFIG_HOME").or_else(|| absolute("HOME").map(|p| p.join(".config")))
        }
        Platform::Mac => absolute("HOME").map(|p| p.join("Library").join("Application Support")),
        Platform::Windows => absolute("LOCALAPPDATA")
            .or_else(|| absolute("USERPROFILE").map(|p| p.join("AppData").join("Local"))),
    };
    Ok(root
        .ok_or("no absolute profile directory; use --profile-file")?
        .join("speedra-rust")
        .join("profiles.json"))
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Profile {
    pub(crate) port: u16,
    pub(crate) name: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
struct Database {
    version: u32,
    profiles: Vec<Profile>,
}
impl Default for Database {
    fn default() -> Self {
        Self {
            version: VERSION,
            profiles: Vec::new(),
        }
    }
}

pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name == name.trim()
        && name.len() <= 256
        && name.chars().count() <= 64
        && name.chars().all(|c| {
            !c.is_control()
                && !matches!(c,
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}' | '\u{2029}' |
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{206f}' | '\u{feff}')
        })
}
fn validate(db: &Database) -> Result<()> {
    if db.version != VERSION {
        return Err("unsupported profile schema version".into());
    }
    if db.profiles.len() > MAX_PROFILES {
        return Err("too many saved profiles (maximum 64)".into());
    }
    let mut ports = std::collections::HashSet::new();
    for p in &db.profiles {
        if p.port == 0 || !valid_name(&p.name) || !ports.insert(p.port) {
            return Err("invalid or duplicate local profile".into());
        }
    }
    Ok(())
}
fn decode(bytes: &[u8]) -> Result<Database> {
    let text = std::str::from_utf8(bytes).map_err(|_| "profile file is not UTF-8")?;
    // Do not echo arbitrary JSON text, names, or imported external addresses in errors.
    let db: Database = serde_json::from_str(text).map_err(|_| "malformed profile file")?;
    validate(&db)?;
    Ok(db)
}

fn read_file(path: &Path, missing_ok: bool) -> Result<Option<Vec<u8>>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if missing_ok && err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    if !meta.file_type().is_file() {
        return Err("profile input must be a regular, non-symlink file".into());
    }
    if meta.len() > MAX_BYTES as u64 {
        return Err("profile file exceeds 128 KiB".into());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    // Reject a last-component symlink even if it races the metadata check;
    // nonblocking open also avoids a swapped-in FIFO hanging this CLI.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err("profile input must be a regular file".into());
    }
    let mut bytes = Vec::new();
    file.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err("profile file exceeds 128 KiB".into());
    }
    Ok(Some(bytes))
}
fn load(path: &Path) -> Result<(Database, Option<Vec<u8>>)> {
    let bytes = read_file(path, true)?;
    let db = bytes
        .as_deref()
        .map(decode)
        .transpose()?
        .unwrap_or_default();
    Ok((db, bytes))
}

// Cooperating writers lock the whole read/modify/replace transaction. A crash
// may leave the lock; fail closed rather than guess whether a writer is alive.
struct Lock {
    path: PathBuf,
    file: Option<File>,
}
impl Lock {
    fn acquire(path: &Path) -> Result<Self> {
        let mut name = path
            .file_name()
            .ok_or("profile path must name a file")?
            .to_os_string();
        name.push(".lock");
        let lock_path = path.with_file_name(name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&lock_path).map_err(|err| {
            if err.kind() == io::ErrorKind::AlreadyExists {
                io::Error::new(
                    err.kind(),
                    "profile write lock exists; another writer or stale lock",
                )
            } else {
                err
            }
        })?;
        Ok(Self {
            path: lock_path,
            file: Some(file),
        })
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        drop(self.file.take()); // close first, especially on Windows
        let _ = fs::remove_file(&self.path);
    }
}
fn parent(path: &Path) -> Result<&Path> {
    if path.file_name().is_none() {
        return Err("profile path must name a file".into());
    }
    Ok(path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new(".")))
}
fn encode(db: &Database) -> Result<Vec<u8>> {
    validate(db)?;
    let mut bytes = serde_json::to_vec_pretty(db)?;
    bytes.push(b'\n');
    if bytes.len() > MAX_BYTES {
        return Err("profile file exceeds 128 KiB".into());
    }
    Ok(bytes)
}
fn replace(path: &Path, db: &Database, expected: Option<&[u8]>) -> Result<()> {
    let bytes = encode(db)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent(path)?)?;
    tmp.write_all(&bytes)?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    // Detect ordinary outside edits as well as cooperating writer lock.
    if read_file(path, true)?.as_deref() != expected {
        return Err("profile file changed during update; retry".into());
    }
    // persist replaces atomically on supported local filesystems. No delete gap.
    tmp.persist(path).map_err(|err| err.error)?;
    Ok(())
}
fn transaction<T>(
    path: &Path,
    change: impl FnOnce(&mut Database) -> Result<(T, bool)>,
) -> Result<T> {
    fs::create_dir_all(parent(path)?)?;
    let _lock = Lock::acquire(path)?;
    let (mut db, bytes) = load(path)?;
    let (result, changed) = change(&mut db)?;
    if changed {
        replace(path, &db, bytes.as_deref())?;
    }
    Ok(result)
}
fn save(path: &Path, profile: Profile) -> Result<()> {
    if profile.port == 0 || !valid_name(&profile.name) {
        return Err("invalid profile: name must be 1-64 plain characters, without controls or outer whitespace".into());
    }
    transaction(path, |db| {
        if let Some(old) = db.profiles.iter_mut().find(|p| p.port == profile.port) {
            let changed = *old != profile;
            *old = profile;
            Ok(((), changed))
        } else {
            if db.profiles.len() >= MAX_PROFILES {
                return Err("profile limit reached (64)".into());
            }
            db.profiles.push(profile);
            Ok(((), true))
        }
    })
}

#[derive(Debug, Default, PartialEq, Eq)]
struct ImportReport {
    added: Vec<Profile>,
    skipped: usize,
    duplicates: usize,
    capacity: usize,
}
fn import_candidates(path: &Path) -> Result<Vec<serde_json::Value>> {
    let bytes = read_file(path, false)?.ok_or("v1 file missing")?;
    let text = std::str::from_utf8(&bytes).map_err(|_| "v1 file is not UTF-8")?;
    #[derive(Deserialize)]
    struct V1 {
        servers: Vec<serde_json::Value>,
    }
    let source: V1 = serde_json::from_str(text).map_err(|_| "malformed v1 server list")?;
    Ok(source.servers)
}
fn plan_import(db: &Database, records: Vec<serde_json::Value>) -> ImportReport {
    let mut report = ImportReport::default();
    let mut ports: std::collections::HashSet<_> = db.profiles.iter().map(|p| p.port).collect();
    for row in records {
        let profile = (|| {
            if row.get("ip")?.as_str()? != "127.0.0.1" {
                return None;
            }
            let port = u16::try_from(row.get("port")?.as_u64()?).ok()?;
            let name = row.get("name")?.as_str()?;
            (port != 0 && valid_name(name)).then(|| Profile {
                port,
                name: name.into(),
            })
        })();
        let Some(profile) = profile else {
            report.skipped += 1;
            continue;
        };
        if !ports.insert(profile.port) {
            report.duplicates += 1;
        } else if db.profiles.len() + report.added.len() >= MAX_PROFILES {
            report.capacity += 1;
        } else {
            report.added.push(profile);
        }
    }
    report
}
fn import(path: &Path, v1: &Path, apply: bool) -> Result<ImportReport> {
    // Refuse ambiguous aliases even if the source happened to contain both schemas.
    if path == v1
        || (fs::canonicalize(path)
            .ok()
            .zip(fs::canonicalize(v1).ok())
            .is_some_and(|(a, b)| a == b))
    {
        return Err("v1 source and Rust destination must be separate files".into());
    }
    let records = import_candidates(v1)?;
    if !apply {
        let (db, _) = load(path)?;
        return Ok(plan_import(&db, records));
    }
    // Avoid creating a directory/lock on an apply with no additions.
    let (db, _) = load(path)?;
    let preview = plan_import(&db, records.clone());
    if preview.added.is_empty() {
        return Ok(preview);
    }
    transaction(path, |db| {
        let report = plan_import(db, records);
        db.profiles.extend(report.added.iter().cloned());
        let changed = !report.added.is_empty();
        Ok((report, changed))
    })
}

#[derive(Debug, PartialEq, Eq)]
pub struct Command {
    path: Option<PathBuf>,
    op: Operation,
}
#[derive(Debug, PartialEq, Eq)]
enum Operation {
    List,
    Save(Profile),
    Select(u16),
    Import { v1: PathBuf, apply: bool },
}

fn parse_port(port: &OsStr) -> std::result::Result<u16, &'static str> {
    port.to_str()
        .and_then(crate::menu::parse_port)
        .ok_or("profile port must be ASCII digits 1-65535")
}
pub fn parse(args: &[OsString]) -> std::result::Result<Command, &'static str> {
    let (path, rest) = match args {
        [flag, path, rest @ ..] if flag == "--profile-file" && !path.is_empty() => {
            (Some(PathBuf::from(path)), rest)
        }
        _ => (None, args),
    };
    let op = match rest {
        [cmd] if cmd == "list" => Operation::List,
        [cmd, port, name] if cmd == "save" => {
            let name = name
                .to_str()
                .filter(|name| valid_name(name))
                .ok_or("invalid profile name")?;
            Operation::Save(Profile {
                port: parse_port(port)?,
                name: name.to_owned(),
            })
        }
        [cmd, port] if cmd == "select" => Operation::Select(parse_port(port)?),
        [cmd, v1] if cmd == "import-preview" || cmd == "import-apply" => Operation::Import {
            v1: PathBuf::from(v1),
            apply: cmd == "import-apply",
        },
        _ => return Err(USAGE),
    };
    Ok(Command { path, op })
}
/// Validated snapshot loaded only by the TTY menu; writes require an explicit
/// save action and must match exactly the bytes the user reviewed.
pub(crate) struct MenuStore {
    path: PathBuf,
    expected: Option<Vec<u8>>,
    pub(crate) profiles: Vec<Profile>,
}
impl MenuStore {
    pub(crate) fn save(&mut self, profile: Profile) -> Result<()> {
        if profile.port == 0 || !valid_name(&profile.name) {
            return Err("invalid profile".into());
        }
        // Check before mkdir/lock as well as under the cooperating writer lock.
        if read_file(&self.path, true)? != self.expected {
            return Err("profile file changed; reopen menu before saving".into());
        }
        fs::create_dir_all(parent(&self.path)?)?;
        let _lock = Lock::acquire(&self.path)?;
        let (mut db, bytes) = load(&self.path)?;
        if bytes != self.expected {
            return Err("profile file changed; reopen menu before saving".into());
        }
        let changed = if let Some(old) = db.profiles.iter_mut().find(|p| p.port == profile.port) {
            let changed = *old != profile;
            *old = profile;
            changed
        } else {
            if db.profiles.len() >= MAX_PROFILES {
                return Err("profile limit reached".into());
            }
            db.profiles.push(profile);
            true
        };
        if changed {
            let written = encode(&db)?;
            replace(&self.path, &db, bytes.as_deref())?;
            self.expected = Some(written);
        }
        // Refresh from the validated database we just wrote while holding lock.
        self.profiles = db.profiles;
        Ok(())
    }
}
pub(crate) fn read_menu(path: Option<&Path>) -> Result<MenuStore> {
    let path = match path {
        Some(path) => path.to_owned(),
        None => resolve_path(Platform::current()?, |key| env::var_os(key))?,
    };
    let (db, expected) = load(&path)?;
    Ok(MenuStore {
        path,
        expected,
        profiles: db.profiles,
    })
}

fn profile_line(p: &Profile) -> String {
    format!("127.0.0.1:{}  {}\n", p.port, p.name)
}
pub fn run(cmd: Command) -> Result<String> {
    let path = match cmd.path {
        Some(path) => path,
        None => resolve_path(Platform::current()?, |key| env::var_os(key))?,
    };
    Ok(match cmd.op {
        Operation::List => {
            let (db, _) = load(&path)?;
            let mut out = format!("Local profiles: {}\n", db.profiles.len());
            for p in &db.profiles {
                out.push_str(&profile_line(p));
            }
            out
        }
        Operation::Save(profile) => {
            let line = profile_line(&profile);
            save(&path, profile)?;
            format!("Saved local profile: {line}No test started.\n")
        }
        Operation::Select(port) => {
            let (db, _) = load(&path)?;
            let p = db
                .profiles
                .iter()
                .find(|p| p.port == port)
                .ok_or("local profile not found")?;
            format!(
                "Selected: {}No test started. Explicitly start with --loopback {port} when your own local server is ready.\n",
                profile_line(p)
            )
        }
        Operation::Import { v1, apply } => {
            let report = import(&path, &v1, apply)?;
            let mut out = format!(
                "{}: {} local profiles, skipped {}, duplicates {}, capacity skipped {}\n",
                if apply {
                    "Import applied"
                } else {
                    "Import preview (no changes)"
                },
                report.added.len(),
                report.skipped,
                report.duplicates,
                report.capacity
            );
            for p in &report.added {
                out.push_str(&profile_line(p));
            }
            out.push_str("No test started; v1 source untouched.\n");
            out
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn profile(port: u16, name: &str) -> Profile {
        Profile {
            port,
            name: name.into(),
        }
    }
    fn test_path(dir: &tempfile::TempDir) -> PathBuf {
        dir.path().join("rust").join("profiles.json")
    }
    fn expect_path(platform: Platform, vars: &[(&str, &Path)]) -> Result<PathBuf> {
        resolve_path(platform, |key| {
            vars.iter()
                .find(|(k, _)| *k == key)
                .map(|(_, p)| p.as_os_str().to_owned())
        })
    }
    #[test]
    fn injected_platform_path_matrix_never_creates_anything() {
        let abs = if cfg!(windows) {
            Path::new("C:\\profile-test")
        } else {
            Path::new("/profile-test")
        };
        let home = abs.join("home");
        let xdg = abs.join("xdg");
        let local = abs.join("local");
        let suffix = Path::new("speedra-rust").join("profiles.json");
        assert_eq!(
            expect_path(
                Platform::Linux,
                &[("HOME", &home), ("XDG_CONFIG_HOME", &xdg)]
            )
            .unwrap(),
            xdg.join(&suffix)
        );
        for xdg in [Path::new(""), Path::new("relative")] {
            assert_eq!(
                expect_path(
                    Platform::Linux,
                    &[("HOME", &home), ("XDG_CONFIG_HOME", xdg)]
                )
                .unwrap(),
                home.join(".config").join(&suffix)
            );
        }
        assert_eq!(
            expect_path(Platform::Mac, &[("HOME", &home), ("XDG_CONFIG_HOME", &xdg)]).unwrap(),
            home.join("Library")
                .join("Application Support")
                .join(&suffix)
        );
        assert_eq!(
            expect_path(
                Platform::Windows,
                &[("USERPROFILE", &home), ("LOCALAPPDATA", &local)]
            )
            .unwrap(),
            local.join(&suffix)
        );
        assert_eq!(
            expect_path(
                Platform::Windows,
                &[
                    ("USERPROFILE", &home),
                    ("LOCALAPPDATA", Path::new("relative"))
                ]
            )
            .unwrap(),
            home.join("AppData").join("Local").join(&suffix)
        );
        for platform in [Platform::Linux, Platform::Mac, Platform::Windows] {
            assert!(expect_path(platform, &[]).is_err());
        }
    }
    #[test]
    fn missing_read_and_empty_import_preview_have_no_side_effects() {
        let dir = tempfile::tempdir().unwrap();
        let path = test_path(&dir);
        assert_eq!(load(&path).unwrap(), (Database::default(), None));
        assert!(!path.parent().unwrap().exists());
        let v1 = dir.path().join("v1.json");
        fs::write(&v1, br#"{"servers":[]}"#).unwrap();
        assert_eq!(import(&path, &v1, false).unwrap(), ImportReport::default());
        assert_eq!(import(&path, &v1, true).unwrap(), ImportReport::default());
        assert!(!path.parent().unwrap().exists());
    }
    #[test]
    fn roundtrip_upsert_stable_order_and_file_limits() {
        let dir = tempfile::tempdir().unwrap();
        let path = test_path(&dir);
        save(&path, profile(5201, "Первый узел")).unwrap();
        save(&path, profile(5202, "second")).unwrap();
        save(&path, profile(5201, "renamed")).unwrap();
        let before = fs::read(&path).unwrap();
        assert_eq!(
            load(&path).unwrap().0.profiles,
            [profile(5201, "renamed"), profile(5202, "second")]
        );
        save(&path, profile(5201, "renamed")).unwrap();
        assert_eq!(fs::read(&path).unwrap(), before);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        for bad in [
            "",
            " ",
            " name",
            "name\n",
            "bad\x1b",
            "bad\u{202e}",
            "bad\u{2066}",
            "bad\u{2028}",
        ] {
            assert!(save(&path, profile(9000, bad)).is_err());
        }
        assert!(save(&path, profile(0, "zero")).is_err());
        assert!(save(&path, profile(9000, &"x".repeat(65))).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        for n in 1..=62 {
            save(&path, profile(n, "small")).unwrap();
        }
        let full = fs::read(&path).unwrap();
        assert!(save(&path, profile(60000, "overflow")).is_err());
        assert_eq!(fs::read(&path).unwrap(), full);
        assert_eq!(load(&path).unwrap().0.profiles.len(), 64);
    }
    #[test]
    fn malformed_future_utf8_and_special_files_are_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profiles.json");
        let cases: &[&[u8]] = &[
            b"",
            b"\xff",
            br#"{"version":2,"profiles":[]}"#,
            br#"{"version":1,"profiles":[{"port":0,"name":"x"}]}"#,
            br#"{"version":1,"profiles":[{"port":5201,"name":"x"},{"port":5201,"name":"y"}]}"#,
            br#"{"version":1,"profiles":[],"servers":[]}"#,
            br#"{"version":1,"profiles":[{"port":5201,"name":"x","host":"no"}]}"#,
        ];
        for bytes in cases {
            fs::write(&path, bytes).unwrap();
            assert!(load(&path).is_err());
            assert!(save(&path, profile(5201, "valid")).is_err());
            assert_eq!(fs::read(&path).unwrap(), *bytes);
            assert!(!dir.path().join("profiles.json.lock").exists());
        }
        let large = vec![b' '; MAX_BYTES + 1];
        fs::write(&path, &large).unwrap();
        assert!(save(&path, profile(5201, "valid")).is_err());
        assert_eq!(fs::read(&path).unwrap(), large);
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(save(&path, profile(5201, "valid")).is_err());
        assert!(path.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            fs::remove_dir(&path).unwrap();
            let original = dir.path().join("old");
            fs::write(&original, b"original").unwrap();
            symlink(&original, &path).unwrap();
            assert!(save(&path, profile(5201, "valid")).is_err());
            assert_eq!(fs::read(&original).unwrap(), b"original");
            assert!(
                fs::symlink_metadata(&path)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
        }
    }
    #[cfg(unix)]
    #[test]
    fn permission_errors_are_not_empty_stores_or_overwrites() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profiles.json");
        save(&path, profile(5201, "original")).unwrap();
        let before = fs::read(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        // Privileged test environments may bypass permission bits; otherwise
        // reject both the read and explicit save. Always restore for cleanup.
        let denied = File::open(&path).is_err();
        let read = load(&path);
        let write = if denied {
            Some(save(&path, profile(5202, "new")))
        } else {
            None
        };
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        if denied {
            assert!(read.is_err());
            assert!(write.unwrap().is_err());
        }
        assert_eq!(fs::read(&path).unwrap(), before);
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o500)).unwrap();
        let probe = dir.path().join("permission-probe");
        let denied = File::create(&probe).is_err();
        let write = if denied {
            Some(save(&path, profile(5202, "new")))
        } else {
            None
        };
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        if denied {
            assert!(write.unwrap().is_err());
        } else {
            fs::remove_file(probe).unwrap();
        }
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[test]
    fn lock_conflict_and_compare_before_atomic_replace_preserve_prior_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("profiles.json");
        save(&path, profile(5201, "existing")).unwrap();
        let before = fs::read(&path).unwrap();
        let lock = Lock::acquire(&path).unwrap();
        assert!(save(&path, profile(5202, "new")).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        drop(lock);
        let mut db = load(&path).unwrap().0;
        db.profiles.push(profile(5202, "new"));
        assert!(replace(&path, &db, None).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        save(&path, profile(5202, "new")).unwrap();
        assert_eq!(load(&path).unwrap().0, db);
    }
    #[test]
    fn explicit_import_preserves_source_and_existing_names_and_skips_nonlocal() {
        let dir = tempfile::tempdir().unwrap();
        let path = test_path(&dir);
        save(&path, profile(5201, "existing")).unwrap();
        let v1 = dir.path().join("servers.json");
        let source = br#"{"servers":[{"ip":"127.0.0.1","port":5201,"name":"other"},{"ip":"127.0.0.1","port":5202,"name":"first","ignored":"metadata"},{"ip":"127.0.0.1","port":5202,"name":"second"},{"ip":"192.0.2.3","port":5203,"name":"not local"},{"ip":"localhost","port":5204,"name":"not literal"},{"ip":"127.0.0.1","port":"5205","name":"wrong type"},{"ip":"127.0.0.1","port":0,"name":"zero"},{"ip":"127.0.0.1","port":5206,"name":"bad\u001b"},null]}"#;
        fs::write(&v1, source).unwrap();
        let before = fs::read(&path).unwrap();
        let preview = import(&path, &v1, false).unwrap();
        assert_eq!(
            preview,
            ImportReport {
                added: vec![profile(5202, "first")],
                skipped: 6,
                duplicates: 2,
                capacity: 0
            }
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(import(&path, &v1, true).unwrap(), preview);
        assert_eq!(fs::read(&v1).unwrap(), source);
        assert_eq!(
            load(&path).unwrap().0.profiles,
            [profile(5201, "existing"), profile(5202, "first")]
        );
        let after = fs::read(&path).unwrap();
        assert!(import(&path, &v1, true).unwrap().added.is_empty());
        assert_eq!(fs::read(&path).unwrap(), after);
        assert!(import(&v1, &v1, true).is_err());
        assert_eq!(fs::read(&v1).unwrap(), source);
    }
    #[test]
    fn menu_store_explicit_save_rename_and_stale_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let path = test_path(&dir);
        let mut menu = read_menu(Some(&path)).unwrap();
        assert!(!path.parent().unwrap().exists());
        menu.save(profile(5201, "Initial")).unwrap();
        assert_eq!(menu.profiles, [profile(5201, "Initial")]);
        let mut stale = read_menu(Some(&path)).unwrap();
        menu.save(profile(5201, "Renamed")).unwrap();
        assert_eq!(menu.profiles, [profile(5201, "Renamed")]);
        let before = fs::read(&path).unwrap();
        assert!(stale.save(profile(5201, "Stale")).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(menu.save(profile(5202, "bad\n")).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        fs::write(&path, b"broken").unwrap();
        assert!(menu.save(profile(5202, "New")).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"broken");
        assert!(read_menu(Some(&path)).is_err());
    }
    #[test]
    fn import_capacity_and_strict_cli() {
        let db = Database {
            version: VERSION,
            profiles: (1..=63).map(|n| profile(n, "a")).collect(),
        };
        let report = plan_import(
            &db,
            vec![
                serde_json::json!({"ip":"127.0.0.1","port":100,"name":"a"}),
                serde_json::json!({"ip":"127.0.0.1","port":101,"name":"b"}),
            ],
        );
        assert_eq!((report.added.len(), report.capacity), (1, 1));
        for args in [
            vec![],
            vec!["select", "0"],
            vec!["save", "5201", "bad\nname"],
            vec!["save", "5201", "good", "extra"],
            vec!["list", "extra"],
            vec!["--profile-file"],
        ] {
            assert!(parse(&args.into_iter().map(OsString::from).collect::<Vec<_>>()).is_err());
        }
    }
}
