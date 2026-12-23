//! The migration steps that produce a store: `spec/storage/migrations.md`.
//!
//! Version N is the result of applying step 1 through step N, in order, to an empty database. The
//! steps this crate ships are the files under `spec/storage/migrations/`, embedded at compile time
//! so the DDL has one home.

use std::borrow::Cow;
use std::fmt;

/// One step: the SQL that takes a store from `version - 1` to `version`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Migration {
    pub version: u32,
    pub sql: Cow<'static, str>,
}

/// The ordered steps a runtime applies, numbered 1 through the runtime's schema version with no
/// gap, because a store at version N-1 can only reach N through step N.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Migrations {
    steps: Vec<Migration>,
}

/// Why a step list is not a migration sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MigrationsError {
    /// No step at all, so the runtime would create a store with no tables.
    Empty,
    /// The step at `index` is numbered `version` instead of `index + 1`.
    VersionOutOfOrder { index: usize, version: u32 },
}

impl fmt::Display for MigrationsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("a migration sequence needs at least one step"),
            Self::VersionOutOfOrder { index, version } => {
                write!(f, "step {index} is numbered {version}, not {}", index + 1)
            }
        }
    }
}

impl std::error::Error for MigrationsError {}

impl Migrations {
    /// The steps this crate ships: `spec/storage/migrations/0001.sql` through `0029.sql`.
    pub fn builtin() -> Self {
        Self {
            steps: vec![
                Migration {
                    version: 1,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0001.sql")),
                },
                Migration {
                    version: 2,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0002.sql")),
                },
                Migration {
                    version: 3,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0003.sql")),
                },
                Migration {
                    version: 4,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0004.sql")),
                },
                Migration {
                    version: 5,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0005.sql")),
                },
                Migration {
                    version: 6,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0006.sql")),
                },
                Migration {
                    version: 7,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0007.sql")),
                },
                Migration {
                    version: 8,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0008.sql")),
                },
                Migration {
                    version: 9,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0009.sql")),
                },
                Migration {
                    version: 10,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0010.sql")),
                },
                Migration {
                    version: 11,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0011.sql")),
                },
                Migration {
                    version: 12,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0012.sql")),
                },
                Migration {
                    version: 13,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0013.sql")),
                },
                Migration {
                    version: 14,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0014.sql")),
                },
                Migration {
                    version: 15,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0015.sql")),
                },
                Migration {
                    version: 16,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0016.sql")),
                },
                Migration {
                    version: 17,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0017.sql")),
                },
                Migration {
                    version: 18,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0018.sql")),
                },
                Migration {
                    version: 19,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0019.sql")),
                },
                Migration {
                    version: 20,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0020.sql")),
                },
                Migration {
                    version: 21,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0021.sql")),
                },
                Migration {
                    version: 22,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0022.sql")),
                },
                Migration {
                    version: 23,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0023.sql")),
                },
                Migration {
                    version: 24,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0024.sql")),
                },
                Migration {
                    version: 25,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0025.sql")),
                },
                Migration {
                    version: 26,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0026.sql")),
                },
                Migration {
                    version: 27,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0027.sql")),
                },
                Migration {
                    version: 28,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0028.sql")),
                },
                Migration {
                    version: 29,
                    sql: Cow::Borrowed(include_str!("../../../spec/storage/migrations/0029.sql")),
                },
            ],
        }
    }

    /// A sequence from explicit steps, which must be numbered 1, 2, 3 and so on.
    pub fn new(steps: Vec<Migration>) -> Result<Self, MigrationsError> {
        if steps.is_empty() {
            return Err(MigrationsError::Empty);
        }
        for (index, step) in steps.iter().enumerate() {
            let expected = u32::try_from(index + 1).unwrap_or(u32::MAX);
            if step.version != expected {
                return Err(MigrationsError::VersionOutOfOrder {
                    index,
                    version: step.version,
                });
            }
        }
        Ok(Self { steps })
    }

    /// The schema version these steps produce: the last step's number.
    pub fn version(&self) -> u32 {
        self.steps.last().map_or(0, |step| step.version)
    }

    /// Every step, in order.
    pub fn steps(&self) -> &[Migration] {
        &self.steps
    }

    /// The steps a store at `from` still has to apply.
    pub fn pending(&self, from: u32) -> &[Migration] {
        let start = self
            .steps
            .iter()
            .position(|step| step.version > from)
            .unwrap_or(self.steps.len());
        &self.steps[start..]
    }
}
