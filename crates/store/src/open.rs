//! Opening a store: `spec/storage/migrations.md` and the connection of
//! `spec/storage/transactions.md`.
//!
//! The procedure establishes that the file is Overcoil's, intact and at a version this runtime
//! knows before anything is written, and every failure before the first write leaves the path
//! exactly as found. A refusal is one of `spec/storage/refusals.json`'s reasons, carried as a
//! typed error; the other errors are environment failures that stop the runtime just the same.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, ffi};

use overcoil_format::string_enum;

use crate::chain::Lockdown;
use crate::keys::{ChainKey, KeyStore};
use crate::migrations::Migrations;
use crate::platform;
use crate::schema::APPLICATION_ID;

string_enum! {
    /// Every reason the runtime refuses to open a store: `spec/storage/refusals.json`.
    pub enum Refusal {
        Untrusted = "store_untrusted",
        Foreign = "store_foreign",
        Corrupt = "store_corrupt",
        VersionUnsupported = "store_version_unsupported",
        MigrationFailed = "store_migration_failed",
    }
}

/// Why a store did not open. The first five variants are the refusals; the rest are failures of
/// the environment the store sits in. Every one stops the runtime from starting.
#[derive(Debug)]
pub enum OpenError {
    /// The store directory or the database file is not what `spec/storage/layout.md` requires.
    Untrusted { path: PathBuf, what: &'static str },
    /// The file is a non-empty database that another program wrote.
    Foreign { application_id: i64 },
    /// The file is not a database, fails `quick_check`, or lacks something the DDL states.
    Corrupt { what: String },
    /// The file was written by a runtime with a newer schema. `written_by` is the product version
    /// `schema_migrations` recorded, when the table could be read.
    VersionUnsupported {
        found: u32,
        supported: u32,
        written_by: Option<String>,
    },
    /// A migration step failed and the transaction rolled back.
    MigrationFailed {
        from: u32,
        step: u32,
        reason: String,
    },
    /// A directory or file under the support directory could not be created or inspected.
    Io { path: PathBuf, source: io::Error },
    /// SQLite failed outside a migration step.
    Sqlite(rusqlite::Error),
    /// A connection setting did not read back as set.
    Setting { pragma: &'static str, read: String },
}

impl OpenError {
    /// The refusal this error reports, or none for an environment failure.
    pub fn refusal(&self) -> Option<Refusal> {
        match self {
            Self::Untrusted { .. } => Some(Refusal::Untrusted),
            Self::Foreign { .. } => Some(Refusal::Foreign),
            Self::Corrupt { .. } => Some(Refusal::Corrupt),
            Self::VersionUnsupported { .. } => Some(Refusal::VersionUnsupported),
            Self::MigrationFailed { .. } => Some(Refusal::MigrationFailed),
            Self::Io { .. } | Self::Sqlite(_) | Self::Setting { .. } => None,
        }
    }
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted { path, what } => write!(f, "{}: {what}", path.display()),
            Self::Foreign { application_id } => {
                write!(f, "the database belongs to application {application_id}")
            }
            Self::Corrupt { what } => write!(f, "the store is corrupt: {what}"),
            Self::VersionUnsupported {
                found,
                supported,
                written_by,
            } => {
                write!(
                    f,
                    "the store is at schema version {found}, above {supported}"
                )?;
                match written_by {
                    Some(product) => write!(f, "; it was written by Overcoil {product}"),
                    None => Ok(()),
                }
            }
            Self::MigrationFailed { from, step, reason } => {
                write!(
                    f,
                    "migration step {step} from version {from} failed: {reason}"
                )
            }
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Sqlite(source) => write!(f, "sqlite: {source}"),
            Self::Setting { pragma, read } => {
                write!(f, "PRAGMA {pragma} read back as {read} after being set")
            }
        }
    }
}

impl std::error::Error for OpenError {}

impl From<rusqlite::Error> for OpenError {
    fn from(source: rusqlite::Error) -> Self {
        Self::Sqlite(source)
    }
}

/// What the runtime supplies when it opens a store: the product version a migration records, and
/// the instant it applies to `schema_migrations.applied_at` and to a backup's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenOptions<'a> {
    pub product_version: &'a str,
    pub now_ms: i64,
}

/// An open store: the one writing connection, the key store the chain's key and head live in,
/// and what verification has observed.
pub struct Store {
    pub(crate) conn: Connection,
    pub(crate) keys: Arc<dyn KeyStore>,
    /// The lockdown a verification observed. It lasts for the life of the open store.
    pub(crate) lockdown: Option<Lockdown>,
    /// The key a verification read, for the commitments computed under it.
    pub(crate) commitment_key: Option<ChainKey>,
    /// The run changes committed since the runtime last took them, oldest first
    /// ([`crate::runs::RunChange`]).
    pub(crate) run_changes: Vec<crate::runs::RunChange>,
    /// The human decision the runtime serves while it holds the store, whose own commit
    /// resolves the refused decisions it decides again ([`crate::problems::Deciding`]).
    pub(crate) deciding: Option<crate::problems::Deciding>,
    /// How long the retention job keeps a problem after it was recorded.
    pub(crate) problem_lifetime_ms: i64,
    /// What opening found and did to the schema, which the runtime log records.
    pub(crate) opened: Opened,
}

/// What opening the store did to its schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    /// The store was created.
    Created,
    /// The store was migrated forward from this version.
    Migrated { from: u32 },
    /// The store was at the runtime's version already.
    Current,
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Store")
            .field("path", &self.conn.path())
            .field("lockdown", &self.lockdown)
            .finish()
    }
}

impl Store {
    /// What opening the store did to its schema.
    pub fn opened(&self) -> Opened {
        self.opened
    }

    /// `PRAGMA user_version` of the open store.
    pub fn schema_version(&self) -> Result<u32, OpenError> {
        read_user_version(&self.conn)
    }

    /// Reads every connection setting back and fails when one is not as
    /// `spec/storage/transactions.md` requires.
    pub fn check_settings(&self) -> Result<(), OpenError> {
        check_settings(&self.conn)
    }
}

/// Where the store's files sit under the support directory.
struct Paths {
    store_dir: PathBuf,
    db: PathBuf,
    backups: PathBuf,
}

impl Paths {
    fn under(support: &Path) -> Self {
        let store_dir = support.join("store");
        Self {
            db: store_dir.join("overcoil.db"),
            backups: store_dir.join("backups"),
            store_dir,
        }
    }
}

/// What the path check found at the database path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileState {
    Absent,
    Empty,
    Present,
}

/// Runs the opening procedure and returns the writing connection, configured. `migrations` is the
/// sequence this runtime applies; its last step's number is the runtime's schema version.
pub(crate) fn open_writer(
    support: &Path,
    migrations: &Migrations,
    options: &OpenOptions<'_>,
) -> Result<(Connection, Opened), OpenError> {
    let paths = Paths::under(support);
    let state = check_path(support, &paths)?;
    if state == FileState::Absent {
        create_empty_file(&paths.db)?;
    }
    let mut conn = Connection::open_with_flags(
        &paths.db,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;

    let header = read_header(&conn)?;
    // An empty database is treated as absent whatever its application ID says, because a file
    // with no tables holds nothing that could be lost by creating the store in it.
    let fresh = header.user_version == 0 && header.table_count == 0;
    if !fresh && header.application_id != i64::from(APPLICATION_ID) {
        return Err(OpenError::Foreign {
            application_id: header.application_id,
        });
    }
    let supported = migrations.version();
    if header.user_version > supported {
        return Err(OpenError::VersionUnsupported {
            found: header.user_version,
            supported,
            written_by: last_product_version(&conn),
        });
    }
    if !fresh {
        quick_check(&conn)?;
    }
    let mut configured = false;
    let opened = if fresh {
        Opened::Created
    } else if header.user_version < supported {
        Opened::Migrated {
            from: header.user_version,
        }
    } else {
        Opened::Current
    };
    if header.user_version < supported {
        // The connection is set before its first write, which is the migration when there is one;
        // a store refused above was never written through and keeps its bytes.
        configure(&conn)?;
        configured = true;
        if !fresh {
            backup(&conn, &paths, header.user_version, options.now_ms)?;
        }
        migrate(&mut conn, migrations, header.user_version, options)?;
        if !fresh {
            prune_backups(&paths)?;
        }
    }
    check_shape(&conn, migrations)?;
    if !configured {
        configure(&conn)?;
    }
    crate::history::register(&conn)?;
    Ok((conn, opened))
}

/// Step 1: the store directory and the database file are what `spec/storage/layout.md` requires,
/// or the store is `store_untrusted`. Absent directories are created with mode 0700 first.
fn check_path(support: &Path, paths: &Paths) -> Result<FileState, OpenError> {
    create_private_dir(support)?;
    create_private_dir(&paths.store_dir)?;
    let uid = platform::current_uid();
    let dir = fs::symlink_metadata(&paths.store_dir).map_err(|source| OpenError::Io {
        path: paths.store_dir.clone(),
        source,
    })?;
    if !dir.file_type().is_dir() {
        return Err(OpenError::Untrusted {
            path: paths.store_dir.clone(),
            what: "the store directory is not a directory",
        });
    }
    if dir.uid() != uid {
        return Err(OpenError::Untrusted {
            path: paths.store_dir.clone(),
            what: "the store directory is owned by another user",
        });
    }
    let file = match fs::symlink_metadata(&paths.db) {
        Ok(file) => file,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(FileState::Absent),
        Err(source) => {
            return Err(OpenError::Io {
                path: paths.db.clone(),
                source,
            });
        }
    };
    if !file.file_type().is_file() {
        return Err(OpenError::Untrusted {
            path: paths.db.clone(),
            what: "the database is not a regular file",
        });
    }
    if file.uid() != uid {
        return Err(OpenError::Untrusted {
            path: paths.db.clone(),
            what: "the database is owned by another user",
        });
    }
    if file.mode() & 0o077 != 0 {
        return Err(OpenError::Untrusted {
            path: paths.db.clone(),
            what: "the database grants a permission to group or others",
        });
    }
    Ok(if file.len() == 0 {
        FileState::Empty
    } else {
        FileState::Present
    })
}

fn create_private_dir(path: &Path) -> Result<(), OpenError> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(source) => Err(OpenError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Creates the database file with mode 0600 before SQLite opens it, so no moment exists in which
/// the file has the mode the process's umask would give it.
fn create_empty_file(path: &Path) -> Result<(), OpenError> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map(drop)
        .map_err(|source| OpenError::Io {
            path: path.to_path_buf(),
            source,
        })
}

struct Header {
    application_id: i64,
    user_version: u32,
    table_count: i64,
}

/// Step 3: the header. A file SQLite does not recognize fails the first pragma with
/// `SQLITE_NOTADB`, which is `store_corrupt`.
fn read_header(conn: &Connection) -> Result<Header, OpenError> {
    let application_id: i64 = match conn.query_row("PRAGMA application_id", [], |row| row.get(0)) {
        Ok(id) => id,
        Err(rusqlite::Error::SqliteFailure(
            ffi::Error {
                code: ffi::ErrorCode::NotADatabase,
                ..
            },
            _,
        )) => {
            return Err(OpenError::Corrupt {
                what: "the file is not a SQLite database".to_owned(),
            });
        }
        Err(source) => return Err(OpenError::Sqlite(source)),
    };
    let user_version = read_user_version(conn)?;
    let table_count: i64 =
        conn.query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))?;
    Ok(Header {
        application_id,
        user_version,
        table_count,
    })
}

fn read_user_version(conn: &Connection) -> Result<u32, OpenError> {
    let raw: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    u32::try_from(raw).map_err(|_| OpenError::Corrupt {
        what: format!("user_version is {raw}"),
    })
}

/// The product version of the last migration a store recorded, for the version refusal's message.
/// A store whose table cannot be read still reports the refusal, without the name.
fn last_product_version(conn: &Connection) -> Option<String> {
    conn.query_row(
        "SELECT product_version FROM schema_migrations ORDER BY version DESC LIMIT 1",
        [],
        |row| row.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

/// Step 5: `PRAGMA quick_check` returns exactly one row reading `ok`.
fn quick_check(conn: &Connection) -> Result<(), OpenError> {
    let mut statement = conn.prepare("PRAGMA quick_check")?;
    let rows: Vec<String> = statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    if rows.len() == 1 && rows[0] == "ok" {
        Ok(())
    } else {
        Err(OpenError::Corrupt {
            what: format!("quick_check: {}", rows.join("; ")),
        })
    }
}

/// The settings of `spec/storage/transactions.md`, each read back after it is set.
fn configure(conn: &Connection) -> Result<(), OpenError> {
    let journal_mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    if !journal_mode.eq_ignore_ascii_case("wal") {
        return Err(OpenError::Setting {
            pragma: "journal_mode",
            read: journal_mode,
        });
    }
    conn.execute_batch(
        "PRAGMA synchronous = FULL;
         PRAGMA fullfsync = ON;
         PRAGMA checkpoint_fullfsync = ON;
         PRAGMA foreign_keys = ON;",
    )?;
    check_settings(conn)
}

fn check_settings(conn: &Connection) -> Result<(), OpenError> {
    let journal_mode: String = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
    if !journal_mode.eq_ignore_ascii_case("wal") {
        return Err(OpenError::Setting {
            pragma: "journal_mode",
            read: journal_mode,
        });
    }
    // synchronous reads back as its numeric level, and FULL is 2.
    for (pragma, expected) in [
        ("synchronous", 2),
        ("fullfsync", 1),
        ("checkpoint_fullfsync", 1),
        ("foreign_keys", 1),
    ] {
        let read: i64 = conn.query_row(&format!("PRAGMA {pragma}"), [], |row| row.get(0))?;
        if read != expected {
            return Err(OpenError::Setting {
                pragma,
                read: read.to_string(),
            });
        }
    }
    Ok(())
}

/// The pre-migration copy: `VACUUM INTO` from a read transaction, named by the version it holds
/// and the instant it was taken, with mode 0600.
fn backup(conn: &Connection, paths: &Paths, from: u32, now_ms: i64) -> Result<(), OpenError> {
    create_private_dir(&paths.backups)?;
    let path = paths.backups.join(format!("overcoil-v{from}-{now_ms}.db"));
    let target = path.to_str().ok_or_else(|| OpenError::Io {
        path: path.clone(),
        source: io::Error::new(io::ErrorKind::InvalidInput, "the path is not UTF-8"),
    })?;
    conn.execute("VACUUM INTO ?1", [target])?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).map_err(|source| OpenError::Io {
        path: path.clone(),
        source,
    })
}

/// After a migration succeeds, the two most recent backups stay and older ones go. A file whose
/// name does not carry an instant is left alone: the runtime deletes only what it wrote.
fn prune_backups(paths: &Paths) -> Result<(), OpenError> {
    let entries = fs::read_dir(&paths.backups).map_err(|source| OpenError::Io {
        path: paths.backups.clone(),
        source,
    })?;
    let mut backups: Vec<(i64, PathBuf)> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| OpenError::Io {
            path: paths.backups.clone(),
            source,
        })?;
        let name = entry.file_name();
        let instant = name
            .to_str()
            .and_then(|name| name.strip_prefix("overcoil-v"))
            .and_then(|rest| rest.strip_suffix(".db"))
            .and_then(|rest| rest.split_once('-'))
            .and_then(|(_, instant)| instant.parse::<i64>().ok());
        if let Some(instant) = instant {
            backups.push((instant, entry.path()));
        }
    }
    backups.sort_by_key(|backup| std::cmp::Reverse(backup.0));
    for (_, path) in backups.into_iter().skip(2) {
        fs::remove_file(&path).map_err(|source| OpenError::Io { path, source })?;
    }
    Ok(())
}

/// Step 6, and the creation of a fresh store: every pending step inside one transaction, so the
/// store is at the old version or the new one and never between. Each step must leave
/// `user_version` at its own number, and the runtime records the step in `schema_migrations`.
fn migrate(
    conn: &mut Connection,
    migrations: &Migrations,
    from: u32,
    options: &OpenOptions<'_>,
) -> Result<(), OpenError> {
    let failed = |step: u32, reason: String| OpenError::MigrationFailed { from, step, reason };
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for step in migrations.pending(from) {
        tx.execute_batch(&step.sql)
            .map_err(|error| failed(step.version, error.to_string()))?;
        let reached =
            read_user_version(&tx).map_err(|error| failed(step.version, error.to_string()))?;
        if reached != step.version {
            return Err(failed(
                step.version,
                format!("the step left user_version at {reached}"),
            ));
        }
        tx.execute(
            "INSERT INTO schema_migrations (version, from_version, product_version, applied_at)
             VALUES (?1, ?2, ?3, ?4)",
            (
                step.version,
                step.version - 1,
                options.product_version,
                options.now_ms,
            ),
        )
        .map_err(|error| failed(step.version, error.to_string()))?;
    }
    tx.commit()
        .map_err(|error| failed(migrations.version(), error.to_string()))
}

/// One column as `pragma_table_xinfo` describes it. `hidden` is 2 or 3 for a generated column.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Column {
    name: String,
    declared_type: String,
    not_null: bool,
    primary_key: i64,
    hidden: i64,
}

/// The tables with their columns, and the index names, of one database.
#[derive(Debug, Default, PartialEq, Eq)]
struct Shape {
    tables: BTreeMap<String, Vec<Column>>,
    indexes: BTreeSet<String>,
}

fn read_shape(conn: &Connection) -> Result<Shape, OpenError> {
    let mut shape = Shape::default();
    let mut objects = conn.prepare(
        "SELECT type, name FROM sqlite_master
         WHERE type IN ('table', 'index') AND name NOT LIKE 'sqlite_%'",
    )?;
    let names: Vec<(String, String)> = objects
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut columns = conn.prepare(
        "SELECT name, type, \"notnull\", pk, hidden FROM pragma_table_xinfo(?1) ORDER BY cid",
    )?;
    for (kind, name) in names {
        if kind == "index" {
            shape.indexes.insert(name);
            continue;
        }
        let listed: Vec<Column> = columns
            .query_map([&name], |row| {
                Ok(Column {
                    name: row.get(0)?,
                    declared_type: row.get(1)?,
                    not_null: row.get::<_, i64>(2)? != 0,
                    primary_key: row.get(3)?,
                    hidden: row.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        shape.tables.insert(name, listed);
    }
    Ok(shape)
}

/// Step 7: every table, index and column the steps state exists in the store with the type they
/// state, checked against the shape the same steps produce in an empty database.
fn check_shape(conn: &Connection, migrations: &Migrations) -> Result<(), OpenError> {
    let reference = Connection::open_in_memory()?;
    for step in migrations.steps() {
        reference.execute_batch(&step.sql)?;
    }
    let expected = read_shape(&reference)?;
    let found = read_shape(conn)?;
    for (table, columns) in &expected.tables {
        let Some(live) = found.tables.get(table) else {
            return Err(OpenError::Corrupt {
                what: format!("table {table} is missing"),
            });
        };
        for column in columns {
            let Some(live_column) = live.iter().find(|c| c.name == column.name) else {
                return Err(OpenError::Corrupt {
                    what: format!("column {table}.{} is missing", column.name),
                });
            };
            if live_column != column {
                return Err(OpenError::Corrupt {
                    what: format!(
                        "column {table}.{} is declared {:?}, not {:?}",
                        column.name, live_column, column
                    ),
                });
            }
        }
    }
    if let Some(index) = expected.indexes.difference(&found.indexes).next() {
        return Err(OpenError::Corrupt {
            what: format!("index {index} is missing"),
        });
    }
    Ok(())
}
