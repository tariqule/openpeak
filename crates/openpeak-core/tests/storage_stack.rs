//! Proves the storage stack: SQLCipher + FTS5 + sqlite-vec in one encrypted file.
use rusqlite::{Connection, ffi::sqlite3_auto_extension};

#[test]
fn encrypted_fts_and_vectors_share_one_file() {
    unsafe {
        #[allow(clippy::missing_transmute_annotations)]
        sqlite3_auto_extension(Some(std::mem::transmute(sqlite_vec::sqlite3_vec_init as *const ())));
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "key", format!("x'{}'", "ab".repeat(32))).unwrap();
    let cipher: String = db.query_row("PRAGMA cipher_version", [], |r| r.get(0)).unwrap();
    println!("cipher {cipher}");
    db.pragma_update(None, "journal_mode", "WAL").unwrap();
    db.execute_batch(
        "CREATE VIRTUAL TABLE f USING fts5(t);
         INSERT INTO f VALUES ('canaryplaintext stripe webhook');
         CREATE VIRTUAL TABLE v USING vec0(e float[3]);
         INSERT INTO v(rowid, e) VALUES (1, '[1,0,0]'), (2, '[0,1,0]');",
    )
    .unwrap();
    let hit: i64 = db
        .query_row("SELECT count(*) FROM f WHERE f MATCH 'stripe'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(hit, 1);
    let near: i64 = db
        .query_row(
            "SELECT rowid FROM v WHERE e MATCH '[0,0.9,0]' ORDER BY distance LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(near, 2);
    // The WAL is still open here, so it is checked as well as the main file.
    for f in std::fs::read_dir(dir.path()).unwrap() {
        let bytes = std::fs::read(f.unwrap().path()).unwrap();
        assert!(!bytes.windows(15).any(|w| w == b"canaryplaintext"));
        assert!(!bytes.starts_with(b"SQLite format 3"));
    }
}
