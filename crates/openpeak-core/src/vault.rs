//! Encrypted per-workspace storage. Each workspace has its own folder, key and database.
use std::{
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Mutex, Once},
};

use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::error::{Code, Error, Result, err};

/// Ordered migrations. Never edit a released entry; add a new one.
const MIGRATIONS: &[&str] = &[include_str!("schema.sql"), include_str!("schema-2.sql")];
const KEYCHAIN_SERVICE: &str = "app.openpeak.workspace";

type Key = Zeroizing<[u8; 32]>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protection {
    Keychain,
    Passphrase,
}

/// Stored beside the database. Holds the database key only in encrypted form.
#[derive(Clone, Serialize, Deserialize)]
struct Envelope {
    version: u32,
    id: String,
    name: String,
    protection: Protection,
    salt: String,
    nonce: String,
    wrapped: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceInfo {
    pub id: String,
    pub name: String,
    pub protection: Protection,
}

pub struct Vault {
    pub info: WorkspaceInfo,
    pub db: Connection,
    dir: PathBuf,
    key: Key,
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Result<Vec<u8>> {
    let bad = Error {
        code: Code::IntegrityFailure,
        message: "The workspace key file is damaged".into(),
    };
    if !s.is_ascii() || s.len() % 2 != 0 {
        return Err(bad);
    }
    let bytes: std::result::Result<_, _> = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16))
        .collect();
    bytes.map_err(|_| bad)
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("the operating system has no random source");
    b
}

pub fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Derives a key in memory that goes straight back to the system. macOS keeps a freed 64 MB heap block
/// for as long as the process runs, which was nine tenths of the idle service.
fn derive(passphrase: &[u8], salt: &[u8], key: &mut [u8]) -> argon2::Result<()> {
    let params = argon2::Params::new(64 * 1024, 3, 1, Some(32))?;
    let blocks = params.block_count();
    let size = blocks * size_of::<argon2::Block>();
    let hasher = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    // SAFETY: a new private mapping of `size` zeroed bytes. Zero bytes are a valid Block, pages are aligned
    // more strictly than Block, and the slice is not used after the mapping is removed.
    unsafe {
        let at = libc::mmap(
            std::ptr::null_mut(),
            size,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANON,
            -1,
            0,
        );
        if at == libc::MAP_FAILED {
            return Err(argon2::Error::MemoryTooMuch);
        }
        let done =
            hasher.hash_password_into_with_memory(passphrase, salt, key, std::slice::from_raw_parts_mut(at.cast(), blocks));
        libc::munmap(at, size);
        done
    }
}

fn wrapping_key(e: &Envelope, passphrase: Option<&str>, create: bool) -> Result<Key> {
    let mut key: Key = Zeroizing::new([0; 32]);
    match e.protection {
        Protection::Passphrase => {
            let Some(p) = passphrase else {
                return err(Code::Locked, "This workspace needs its passphrase");
            };
            derive(p.as_bytes(), &unhex(&e.salt)?, key.as_mut()).or_else(|_| err(Code::Internal, "Could not derive the key"))?;
        }
        Protection::Keychain => {
            let fail = |_| Error {
                code: Code::PermissionRequired,
                message: "The system keychain refused access".into(),
            };
            let entry = keyring::Entry::new(KEYCHAIN_SERVICE, &e.id).map_err(fail)?;
            if create {
                *key = random();
                entry.set_secret(key.as_ref()).map_err(fail)?;
            } else {
                let secret = Zeroizing::new(entry.get_secret().map_err(fail)?);
                if secret.len() != 32 {
                    return err(Code::IntegrityFailure, "The keychain entry is damaged");
                }
                key.copy_from_slice(&secret);
            }
        }
    }
    Ok(key)
}

fn aad(e: &Envelope) -> String {
    format!("openpeak/{}/{}/{:?}", e.version, e.id, e.protection)
}

fn seal(info: &WorkspaceInfo, protection: Protection, passphrase: Option<&str>, db_key: &Key) -> Result<Envelope> {
    let nonce: [u8; 24] = random();
    let mut e = Envelope {
        version: 1,
        id: info.id.clone(),
        name: info.name.clone(),
        protection,
        salt: hex(&random::<16>()),
        nonce: hex(&nonce),
        wrapped: String::new(),
    };
    let kek = wrapping_key(&e, passphrase, true)?;
    let sealed = XChaCha20Poly1305::new(kek.as_ref().into())
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: db_key.as_ref(),
                aad: aad(&e).as_bytes(),
            },
        )
        .or_else(|_| err(Code::Internal, "Could not protect the workspace key"))?;
    e.wrapped = hex(&sealed);
    Ok(e)
}

fn unseal(e: &Envelope, passphrase: Option<&str>) -> Result<Key> {
    if e.version != 1 {
        return err(Code::UnsupportedCapability, "This workspace was made by a newer OpenPeak");
    }
    let nonce = unhex(&e.nonce)?;
    if nonce.len() != 24 {
        return err(Code::IntegrityFailure, "The workspace key file is damaged");
    }
    let kek = wrapping_key(e, passphrase, false)?;
    let plain = Zeroizing::new(
        XChaCha20Poly1305::new(kek.as_ref().into())
            .decrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &unhex(&e.wrapped)?,
                    aad: aad(e).as_bytes(),
                },
            )
            .or_else(|_| err(Code::Unauthorized, "Wrong passphrase or damaged key"))?,
    );
    let mut key: Key = Zeroizing::new([0; 32]);
    if plain.len() != 32 {
        return err(Code::IntegrityFailure, "The workspace key file is damaged");
    }
    key.copy_from_slice(&plain);
    Ok(key)
}

/// Writes a private file so that a crash leaves either the old or the new version.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", hex(&random::<4>())));
    let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn private_dir(path: &Path) -> Result<()> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    Ok(())
}

fn open_db(path: &Path, key: &Key) -> Result<Connection> {
    static VECTORS: Once = Once::new();
    // SAFETY: sqlite3_vec_init has the signature SQLite expects of an extension entry point.
    VECTORS.call_once(|| unsafe {
        #[allow(clippy::missing_transmute_annotations)]
        rusqlite::ffi::sqlite3_auto_extension(Some(std::mem::transmute(sqlite_vec::sqlite3_vec_init as *const ())));
    });
    let db = Connection::open(path)?;
    let pragma = Zeroizing::new(format!("x'{}'", hex(key.as_ref())));
    db.pragma_update(None, "key", pragma.as_str())?;
    db.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))?;
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    db.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;
         PRAGMA temp_store=MEMORY; PRAGMA secure_delete=ON; PRAGMA cache_size=-8192;",
    )?;
    Ok(db)
}

fn migrate(db: &mut Connection, dir: &Path, key: &Key, migrations: &[&str]) -> Result<()> {
    // A second unlock during a long upgrade waits, then finds nothing left to do.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let have = db.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))? as usize;
    if have > migrations.len() {
        return err(
            Code::UnsupportedCapability,
            "This workspace was made by a newer OpenPeak. Update the app to open it.",
        );
    }
    if have == migrations.len() {
        return Ok(());
    }
    if have > 0 {
        copy_db(db, &dir.join(format!("before-v{}.db", have + 1)), key)?;
    }
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    for sql in &migrations[have..] {
        tx.execute_batch(sql)?;
    }
    tx.pragma_update(None, "user_version", migrations.len() as u32)?;
    tx.commit()?;
    Ok(())
}

/// Consistent encrypted copy, verified before it replaces `to`.
fn copy_db(db: &Connection, to: &Path, key: &Key) -> Result<()> {
    let tmp = to.with_extension("partial");
    let _ = fs::remove_file(&tmp);
    {
        let mut out = open_db(&tmp, key)?;
        rusqlite::backup::Backup::new(db, &mut out)?.run_to_completion(256, std::time::Duration::ZERO, None)?;
        out.pragma_update(None, "journal_mode", "DELETE")?;
        let ok: String = out.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        if ok != "ok" {
            return err(Code::IntegrityFailure, "The backup did not pass its integrity check");
        }
    }
    fs::rename(tmp, to)?;
    Ok(())
}

fn valid_id(id: &str) -> Result<()> {
    if id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(());
    }
    err(Code::InvalidInput, "Invalid workspace ID")
}

fn check_passphrase(p: Option<&str>) -> Result<()> {
    if p.is_some_and(|p| p.chars().count() < 10) {
        return err(Code::InvalidInput, "Use a passphrase of at least 10 characters");
    }
    Ok(())
}

impl Vault {
    /// Creates a workspace. Without a passphrase, the system keychain protects the key.
    pub fn create(home: &Path, name: &str, passphrase: Option<&str>) -> Result<Vault> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 {
            return err(Code::InvalidInput, "Workspace names need 1 to 80 characters");
        }
        check_passphrase(passphrase)?;
        let protection = if passphrase.is_some() {
            Protection::Passphrase
        } else {
            Protection::Keychain
        };
        let info = WorkspaceInfo {
            id: hex(&random::<16>()),
            name: name.into(),
            protection,
        };
        let key: Key = Zeroizing::new(random());
        let envelope = seal(&info, protection, passphrase, &key)?;
        let dir = home.join("workspaces").join(&info.id);
        private_dir(&dir)?;
        write_private(&dir.join("key.json"), &serde_json::to_vec_pretty(&envelope)?)?;
        Self::finish(info, dir, key)
    }

    pub fn list(home: &Path) -> Result<Vec<WorkspaceInfo>> {
        let mut out = vec![];
        let Ok(entries) = fs::read_dir(home.join("workspaces")) else {
            return Ok(out);
        };
        for entry in entries.flatten() {
            if let Ok(bytes) = fs::read(entry.path().join("key.json"))
                && let Ok(e) = serde_json::from_slice::<Envelope>(&bytes)
            {
                out.push(WorkspaceInfo {
                    id: e.id,
                    name: e.name,
                    protection: e.protection,
                });
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    pub fn open(home: &Path, id: &str, passphrase: Option<&str>) -> Result<Vault> {
        valid_id(id)?;
        let dir = home.join("workspaces").join(id);
        let e: Envelope = serde_json::from_slice(&fs::read(dir.join("key.json"))?)?;
        if e.id != id {
            return err(Code::IntegrityFailure, "The workspace key file belongs to another workspace");
        }
        let key = unseal(&e, passphrase)?;
        Self::finish(
            WorkspaceInfo {
                id: e.id,
                name: e.name,
                protection: e.protection,
            },
            dir,
            key,
        )
    }

    fn finish(info: WorkspaceInfo, dir: PathBuf, key: Key) -> Result<Vault> {
        let mut db = open_db(&dir.join("vault.db"), &key)?;
        migrate(&mut db, &dir, &key, MIGRATIONS)?;
        Ok(Vault { info, db, dir, key })
    }

    /// A second connection, so that long imports do not block reads.
    pub fn connect(&self) -> Result<Connection> {
        open_db(&self.dir.join("vault.db"), &self.key)
    }

    /// Writes an encrypted backup folder that opens with `passphrase` on any computer.
    pub fn backup(&self, to: &Path, passphrase: &str) -> Result<()> {
        check_passphrase(Some(passphrase))?;
        if to.exists() {
            return err(Code::Conflict, "Choose a backup folder that does not exist yet");
        }
        private_dir(to)?;
        copy_db(&self.db, &to.join("vault.db"), &self.key)?;
        let e = seal(&self.info, Protection::Passphrase, Some(passphrase), &self.key)?;
        write_private(&to.join("key.json"), &serde_json::to_vec_pretty(&e)?)
    }

    /// Restores a backup as a workspace. Never replaces an existing one.
    pub fn restore(home: &Path, from: &Path, passphrase: &str) -> Result<Vault> {
        let e: Envelope = serde_json::from_slice(&fs::read(from.join("key.json"))?)?;
        valid_id(&e.id)?;
        unseal(&e, Some(passphrase))?;
        let dir = home.join("workspaces").join(&e.id);
        if dir.exists() {
            return err(Code::Conflict, "This workspace already exists here");
        }
        private_dir(&dir)?;
        fs::copy(from.join("vault.db"), dir.join("vault.db"))?;
        write_private(&dir.join("key.json"), &serde_json::to_vec_pretty(&e)?)?;
        Self::open(home, &e.id, Some(passphrase))
    }
}

/// Appends to the hash-chained audit log. `object` must not contain imported content.
pub fn audit(db: &Connection, actor: &str, action: &str, object: &str) -> Result<()> {
    let prev: String = db
        .query_row("SELECT hash FROM audit ORDER BY seq DESC LIMIT 1", [], |r| r.get(0))
        .or_else(|e| {
            if e == rusqlite::Error::QueryReturnedNoRows {
                Ok(String::new())
            } else {
                Err(e)
            }
        })?;
    let at = crate::now();
    let hash = audit_hash(&prev, &at, actor, action, object);
    db.execute(
        "INSERT INTO audit(at, actor, action, object, prev_hash, hash) VALUES (?,?,?,?,?,?)",
        (&at, actor, action, object, &prev, &hash),
    )?;
    Ok(())
}

fn audit_hash(prev: &str, at: &str, actor: &str, action: &str, object: &str) -> String {
    sha256(serde_json::json!([prev, at, actor, action, object]).to_string().as_bytes())
}

/// Finds the first altered entry. Tamper-evident only: someone with the key could rebuild the chain.
pub fn verify_audit(db: &Connection) -> Result<Option<i64>> {
    let mut q = db.prepare("SELECT seq, at, actor, action, object, prev_hash, hash FROM audit ORDER BY seq")?;
    let mut rows = q.query([])?;
    let mut prev = String::new();
    while let Some(r) = rows.next()? {
        let s = |i| r.get::<_, String>(i);
        let hash = s(6)?;
        if s(5)? != prev || audit_hash(&prev, &s(1)?, &s(2)?, &s(3)?, &s(4)?) != hash {
            return Ok(Some(r.get(0)?));
        }
        prev = hash;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASS: &str = "correct horse battery";

    #[test]
    fn nothing_readable_on_disk_and_wrong_key_fails() {
        let home = tempfile::tempdir().unwrap();
        let v = Vault::create(home.path(), "Personal", Some(PASS)).unwrap();
        v.db.execute("INSERT INTO setting VALUES ('k', 'canary-7f3a')", []).unwrap();
        audit(&v.db, "user", "test", "canary-7f3a").unwrap();
        for f in fs::read_dir(home.path().join("workspaces").join(&v.info.id)).unwrap() {
            let b = fs::read(f.unwrap().path()).unwrap();
            assert!(!b.windows(11).any(|w| w == b"canary-7f3a"));
        }
        let id = v.info.id.clone();
        drop(v);
        assert_eq!(
            Vault::open(home.path(), &id, Some("wrong passphrase")).err().unwrap().code,
            Code::Unauthorized
        );
        assert_eq!(Vault::open(home.path(), &id, None).err().unwrap().code, Code::Locked);
        assert_eq!(
            Vault::open(home.path(), "../../etc", None).err().unwrap().code,
            Code::InvalidInput
        );
        Vault::open(home.path(), &id, Some(PASS)).unwrap();
    }

    #[test]
    fn backup_restores_elsewhere_and_never_overwrites() {
        let (home, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let v = Vault::create(home.path(), "Work", Some(PASS)).unwrap();
        v.db.execute("INSERT INTO setting VALUES ('k', 'kept')", []).unwrap();
        let to = other.path().join("backup");
        v.backup(&to, "another passphrase").unwrap();
        assert!(Vault::restore(other.path(), &to, PASS).is_err());
        let r = Vault::restore(other.path(), &to, "another passphrase").unwrap();
        assert_eq!(
            r.db.query_row("SELECT value FROM setting", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "kept"
        );
        assert_eq!(
            Vault::restore(other.path(), &to, "another passphrase").err().unwrap().code,
            Code::Conflict
        );
    }

    #[test]
    fn failed_migration_changes_nothing_and_newer_schema_is_refused() {
        let home = tempfile::tempdir().unwrap();
        let mut v = Vault::create(home.path(), "W", Some(PASS)).unwrap();
        let bad = [
            MIGRATIONS[0],
            MIGRATIONS[1],
            "CREATE TABLE extra(x); SELECT nonsense FROM nowhere;",
        ];
        assert!(migrate(&mut v.db, &v.dir, &v.key, &bad).is_err());
        assert!(v.db.prepare("SELECT x FROM extra").is_err());
        assert!(v.dir.join("before-v3.db").exists());
        migrate(
            &mut v.db,
            &v.dir,
            &v.key,
            &[MIGRATIONS[0], MIGRATIONS[1], "CREATE TABLE extra(x);"],
        )
        .unwrap();
        let (id, home2) = (v.info.id.clone(), home.path());
        drop(v);
        assert_eq!(
            Vault::open(home2, &id, Some(PASS)).err().unwrap().code,
            Code::UnsupportedCapability
        );
    }

    #[test]
    fn unlocking_twice_during_an_upgrade_upgrades_once() {
        let home = tempfile::tempdir().unwrap();
        let v = Vault::create(home.path(), "W", Some(PASS)).unwrap();
        v.db.execute("INSERT INTO setting VALUES ('big', hex(randomblob(4000000)))", [])
            .unwrap();
        let next = [MIGRATIONS[0], MIGRATIONS[1], "CREATE TABLE extra(x);"];
        let mut open: Vec<_> = (0..3).map(|_| v.connect().unwrap()).collect();
        std::thread::scope(|s| {
            let all: Vec<_> = open
                .iter_mut()
                .map(|db| s.spawn(|| migrate(db, &v.dir, &v.key, &next)))
                .collect();
            for t in all {
                t.join().unwrap().unwrap();
            }
        });
        let copy = open_db(&v.dir.join("before-v3.db"), &v.key).unwrap();
        assert_eq!(
            copy.query_row("SELECT count(*) FROM setting WHERE key = 'big'", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert!(copy.prepare("SELECT x FROM extra").is_err());
    }

    #[test]
    fn audit_detects_edits() {
        let home = tempfile::tempdir().unwrap();
        let v = Vault::create(home.path(), "W", Some(PASS)).unwrap();
        for a in ["one", "two", "three"] {
            audit(&v.db, "user", a, "x").unwrap();
        }
        assert_eq!(verify_audit(&v.db).unwrap(), None);
        v.db.execute("UPDATE audit SET action = 'edited' WHERE seq = 2", []).unwrap();
        assert_eq!(verify_audit(&v.db).unwrap(), Some(2));
    }
}
