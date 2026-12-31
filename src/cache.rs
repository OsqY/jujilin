use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::db::DbObject;
use crate::state;

pub const CACHE_DIR: &str = "cache";
pub const FILE_DEFS_CACHE: &str = "file-defs.json";

pub fn cache_root(project_root: &Path) -> PathBuf {
    state::state_root(project_root).join(CACHE_DIR)
}

pub fn file_mtime_key(meta: &fs::Metadata) -> (u64, u32, u64) {
    let size = meta.len();
    let (secs, nanos) = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| (d.as_secs(), d.subsec_nanos()))
        .unwrap_or((0, 0));
    (secs, nanos, size)
}

pub fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn sanitize_name(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "default".to_string()
    } else {
        cleaned
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedFileDefs {
    pub mtime_secs: u64,
    pub mtime_nanos: u32,
    pub size: u64,
    pub defs: Vec<(usize, String)>,
}

/// Incremental file-definition cache keyed by normalized path + `(mtime_secs, mtime_nanos, size)`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FileDefCache {
    pub entries: BTreeMap<String, CachedFileDefs>,
    #[serde(skip)]
    pub dirty: bool,
    #[serde(skip)]
    pub hits: usize,
    #[serde(skip)]
    pub misses: usize,
}

impl FileDefCache {
    pub fn load(project_root: &Path) -> Self {
        let p = cache_root(project_root).join(FILE_DEFS_CACHE);
        state::read_optional_json::<Self>(&p)
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    pub fn save_if_dirty(&self, project_root: &Path) -> Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let p = cache_root(project_root).join(FILE_DEFS_CACHE);
        state::write_json(&p, self)
    }

    pub fn get(&mut self, key: &str, stamp: (u64, u32, u64)) -> Option<Vec<(usize, String)>> {
        if let Some(entry) = self.entries.get(key)
            && (entry.mtime_secs, entry.mtime_nanos, entry.size) == stamp
        {
            self.hits += 1;
            return Some(entry.defs.clone());
        }
        self.misses += 1;
        None
    }

    pub fn put(&mut self, key: String, stamp: (u64, u32, u64), defs: Vec<(usize, String)>) {
        self.entries.insert(
            key,
            CachedFileDefs {
                mtime_secs: stamp.0,
                mtime_nanos: stamp.1,
                size: stamp.2,
                defs,
            },
        );
        self.dirty = true;
    }
}

/// Cached live database introspection objects (never stores DSN or credentials!).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbCacheEntry {
    pub database: String,
    pub engine: String,
    pub cached_at_epoch: u64,
    pub objects: Vec<DbObject>,
}

pub fn load_db_cache(project_root: &Path, db_name: &str, ttl_secs: u64) -> Option<DbCacheEntry> {
    let safe = sanitize_name(db_name);
    let p = cache_root(project_root).join(format!("db-{safe}.json"));
    let entry: DbCacheEntry = state::read_optional_json(&p).ok().flatten()?;
    let age = now_epoch_secs().saturating_sub(entry.cached_at_epoch);
    if age <= ttl_secs {
        Some(entry)
    } else {
        None
    }
}

pub fn save_db_cache(
    project_root: &Path,
    db_name: &str,
    engine: &str,
    objects: &[DbObject],
) -> Result<()> {
    let safe = sanitize_name(db_name);
    let p = cache_root(project_root).join(format!("db-{safe}.json"));
    let entry = DbCacheEntry {
        database: db_name.to_string(),
        engine: engine.to_string(),
        cached_at_epoch: now_epoch_secs(),
        objects: objects.to_vec(),
    };
    state::write_json(&p, &entry)
}

#[derive(Debug, Clone, Default)]
pub struct CacheStatus {
    pub dir: PathBuf,
    pub exists: bool,
    pub file_def_entries: usize,
    pub db_cache_files: usize,
    pub total_bytes: u64,
}

pub fn cache_status(project_root: &Path) -> CacheStatus {
    let dir = cache_root(project_root);
    if !dir.exists() {
        return CacheStatus {
            dir,
            exists: false,
            ..Default::default()
        };
    }

    let mut status = CacheStatus {
        dir: dir.clone(),
        exists: true,
        ..Default::default()
    };

    let fdef_path = dir.join(FILE_DEFS_CACHE);
    if fdef_path.exists()
        && let Some(c) = state::read_optional_json::<FileDefCache>(&fdef_path)
            .ok()
            .flatten()
    {
        status.file_def_entries = c.entries.len();
    }

    if let Ok(entries) = fs::read_dir(&dir) {
        for e in entries.flatten() {
            if let Ok(meta) = e.metadata()
                && meta.is_file()
            {
                status.total_bytes += meta.len();
                if let Some(name) = e.file_name().to_str()
                    && name.starts_with("db-")
                    && name.ends_with(".json")
                {
                    status.db_cache_files += 1;
                }
            }
        }
    }

    status
}

pub fn clear_cache(project_root: &Path) -> Result<bool> {
    let dir = cache_root(project_root);
    if !dir.exists() {
        return Ok(false);
    }
    fs::remove_dir_all(&dir)
        .with_context(|| format!("Failed to remove cache directory {}", dir.display()))?;
    Ok(true)
}
