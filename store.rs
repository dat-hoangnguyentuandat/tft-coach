use crate::domain::{
    AssetCatalog, AugmentMeta, ChampionCatalogEntry, CompGuide, ItemMeta, ItemRecipe, StoreStatus,
    SyncedDataset, TraitCatalogEntry,
};
use crate::mechanics::SetMechanicsTables;
use crate::recipes::{verified_set19_base_recipes, RecipeBook};
use anyhow::{Context, Result};
use chrono::{DateTime, Duration, Utc};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Thread-safe SQLite store schema-compatible with `tft-ai-coach` (`tft-ai-coach.db`)
/// while adding `item_recipes`, `champion_catalog`, `trait_catalog`, and `set_mechanics`.
pub struct KnowledgeStore {
    path: PathBuf,
    connection: Mutex<Connection>,
}

impl KnowledgeStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let connection = Connection::open(&path)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        let store = Self {
            path,
            connection: Mutex::new(connection),
        };
        store.migrate()?;
        Ok(store)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn migrate(&self) -> Result<()> {
        let conn = self.connection.lock().unwrap();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS patches (
                patch TEXT PRIMARY KEY, set_number INTEGER NOT NULL, fetched_at TEXT NOT NULL,
                source_updated_at TEXT NOT NULL, is_active INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS comps (
                patch TEXT NOT NULL, slug TEXT NOT NULL, set_number INTEGER NOT NULL, name TEXT NOT NULL,
                tier TEXT NOT NULL, playstyle TEXT NOT NULL, difficulty TEXT NOT NULL, data_json TEXT NOT NULL,
                source_url TEXT NOT NULL, fetched_at TEXT NOT NULL, PRIMARY KEY (patch, slug)
            );
            CREATE TABLE IF NOT EXISTS comp_units (
                patch TEXT NOT NULL, comp_slug TEXT NOT NULL, api_name TEXT NOT NULL, name TEXT NOT NULL,
                role TEXT NOT NULL, stars INTEGER NOT NULL, items_json TEXT NOT NULL,
                PRIMARY KEY (patch, comp_slug, api_name, role)
            );
            CREATE TABLE IF NOT EXISTS comp_items (
                patch TEXT NOT NULL, comp_slug TEXT NOT NULL, holder TEXT NOT NULL, priority_index INTEGER NOT NULL,
                items_json TEXT NOT NULL, PRIMARY KEY (patch, comp_slug, priority_index)
            );
            CREATE TABLE IF NOT EXISTS comp_augments (
                patch TEXT NOT NULL, comp_slug TEXT NOT NULL, api_name TEXT NOT NULL, name TEXT NOT NULL,
                priority_index INTEGER NOT NULL, PRIMARY KEY (patch, comp_slug, api_name)
            );
            CREATE TABLE IF NOT EXISTS items (
                patch TEXT NOT NULL, api_name TEXT NOT NULL, item_type TEXT NOT NULL, tier TEXT NOT NULL,
                name TEXT NOT NULL, data_json TEXT NOT NULL, source_url TEXT NOT NULL,
                PRIMARY KEY (patch, api_name, item_type)
            );
            CREATE TABLE IF NOT EXISTS augments (
                patch TEXT NOT NULL, api_name TEXT NOT NULL, stage TEXT NOT NULL, augment_tier INTEGER NOT NULL,
                tier TEXT NOT NULL, name TEXT NOT NULL, data_json TEXT NOT NULL, source_url TEXT NOT NULL,
                PRIMARY KEY (patch, api_name, stage, augment_tier)
            );
            CREATE TABLE IF NOT EXISTS stage_guides (
                patch TEXT NOT NULL, comp_slug TEXT NOT NULL, stage TEXT NOT NULL, instructions TEXT NOT NULL,
                PRIMARY KEY (patch, comp_slug, stage)
            );
            CREATE TABLE IF NOT EXISTS item_recipes (
                patch TEXT NOT NULL, result_api_name TEXT NOT NULL, result_name TEXT NOT NULL,
                component_a TEXT NOT NULL, component_b TEXT NOT NULL, is_emblem INTEGER NOT NULL DEFAULT 0,
                granted_trait TEXT, provenance TEXT NOT NULL,
                PRIMARY KEY (patch, component_a, component_b)
            );
            CREATE TABLE IF NOT EXISTS champion_catalog (
                patch TEXT NOT NULL, api_name TEXT NOT NULL, name TEXT NOT NULL,
                cost INTEGER NOT NULL, is_playable INTEGER NOT NULL DEFAULT 1, data_json TEXT NOT NULL,
                PRIMARY KEY (patch, api_name)
            );
            CREATE TABLE IF NOT EXISTS trait_catalog (
                patch TEXT NOT NULL, api_name TEXT NOT NULL, name TEXT NOT NULL,
                trait_type TEXT NOT NULL, data_json TEXT NOT NULL,
                PRIMARY KEY (patch, api_name)
            );
            CREATE TABLE IF NOT EXISTS set_mechanics (
                patch TEXT PRIMARY KEY, set_number INTEGER NOT NULL, data_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS sources (
                patch TEXT NOT NULL, source_url TEXT NOT NULL, fetched_at TEXT NOT NULL,
                PRIMARY KEY (patch, source_url)
            );
            CREATE TABLE IF NOT EXISTS fetch_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT, started_at TEXT NOT NULL, finished_at TEXT,
                success INTEGER NOT NULL, patch TEXT, message TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_comps_active ON comps(patch, tier, name);
            CREATE INDEX IF NOT EXISTS idx_items_active ON items(patch, item_type, tier);
            CREATE INDEX IF NOT EXISTS idx_augments_active ON augments(patch, stage, augment_tier, tier);
            CREATE INDEX IF NOT EXISTS idx_champions_active ON champion_catalog(patch, is_playable, cost, name);
            CREATE INDEX IF NOT EXISTS idx_traits_active ON trait_catalog(patch, trait_type, name);",
        )?;

        // Backwards-compatible column migration for pre-existing `item_recipes` tables without `granted_trait`
        let has_granted_trait: bool = {
            let mut stmt = conn.prepare("PRAGMA table_info(item_recipes)")?;
            let cols: Vec<String> = stmt
                .query_map([], |row| row.get::<_, String>(1))?
                .filter_map(Result::ok)
                .collect();
            cols.iter().any(|c| c == "granted_trait")
        };
        if !has_granted_trait {
            conn.execute("ALTER TABLE item_recipes ADD COLUMN granted_trait TEXT", [])?;
        }

        Ok(())
    }

    pub fn begin_fetch(&self) -> Result<i64> {
        let conn = self.connection.lock().unwrap();
        conn.execute(
            "INSERT INTO fetch_history(started_at, success, message) VALUES (?1, 0, 'Sync started')",
            [Utc::now().to_rfc3339()],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn record_fetch_failure(&self, id: i64, message: &str) -> Result<()> {
        self.connection.lock().unwrap().execute(
            "UPDATE fetch_history SET finished_at=?1, success=0, message=?2 WHERE id=?3",
            params![Utc::now().to_rfc3339(), message, id],
        )?;
        Ok(())
    }

    pub fn replace_active_dataset(&self, dataset: &SyncedDataset, fetch_id: i64) -> Result<()> {
        let mut conn = self.connection.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute("UPDATE patches SET is_active=0", [])?;
        tx.execute(
            "INSERT INTO patches(patch,set_number,fetched_at,source_updated_at,is_active) VALUES (?1,?2,?3,?4,1)
             ON CONFLICT(patch) DO UPDATE SET set_number=excluded.set_number,fetched_at=excluded.fetched_at,source_updated_at=excluded.source_updated_at,is_active=1",
            params![
                dataset.patch,
                dataset.set_number,
                dataset.fetched_at,
                dataset.source_updated_at
            ],
        )?;

        tx.execute("DELETE FROM comps WHERE patch=?1", [&dataset.patch])?;
        for comp in &dataset.comps {
            insert_comp(&tx, comp)?;
        }

        tx.execute("DELETE FROM items WHERE patch=?1", [&dataset.patch])?;
        for item in &dataset.items {
            tx.execute(
                "INSERT OR REPLACE INTO items(patch,api_name,item_type,tier,name,data_json,source_url) VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![
                    item.patch,
                    item.api_name,
                    item.item_type,
                    item.tier,
                    item.name,
                    serde_json::to_string(item)?,
                    item.source_url
                ],
            )?;
        }

        tx.execute("DELETE FROM augments WHERE patch=?1", [&dataset.patch])?;
        for aug in &dataset.augments {
            tx.execute(
                "INSERT OR REPLACE INTO augments(patch,api_name,stage,augment_tier,tier,name,data_json,source_url) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    aug.patch,
                    aug.api_name,
                    aug.stage,
                    aug.augment_tier,
                    aug.tier,
                    aug.name,
                    serde_json::to_string(aug)?,
                    aug.source_url
                ],
            )?;
        }

        tx.execute("DELETE FROM item_recipes WHERE patch=?1", [&dataset.patch])?;
        for rec in &dataset.recipes {
            tx.execute(
                "INSERT OR REPLACE INTO item_recipes(patch,result_api_name,result_name,component_a,component_b,is_emblem,granted_trait,provenance) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    dataset.patch,
                    rec.result_api_name,
                    rec.result_name,
                    rec.component_a,
                    rec.component_b,
                    i32::from(rec.is_emblem),
                    rec.granted_trait,
                    rec.provenance
                ],
            )?;
        }

        tx.execute(
            "DELETE FROM champion_catalog WHERE patch=?1",
            [&dataset.patch],
        )?;
        for champ in &dataset.champions {
            tx.execute(
                "INSERT OR REPLACE INTO champion_catalog(patch,api_name,name,cost,is_playable,data_json) VALUES (?1,?2,?3,?4,?5,?6)",
                params![
                    dataset.patch,
                    champ.api_name,
                    champ.name,
                    i64::from(champ.cost),
                    i32::from(champ.is_playable),
                    serde_json::to_string(champ)?
                ],
            )?;
        }

        tx.execute("DELETE FROM trait_catalog WHERE patch=?1", [&dataset.patch])?;
        for tr in &dataset.traits {
            tx.execute(
                "INSERT OR REPLACE INTO trait_catalog(patch,api_name,name,trait_type,data_json) VALUES (?1,?2,?3,?4,?5)",
                params![
                    dataset.patch,
                    tr.api_name,
                    tr.name,
                    tr.trait_type,
                    serde_json::to_string(tr)?
                ],
            )?;
        }

        if let Some(mech) = &dataset.mechanics_tables {
            tx.execute(
                "INSERT OR REPLACE INTO set_mechanics(patch,set_number,data_json) VALUES (?1,?2,?3)",
                params![dataset.patch, dataset.set_number, serde_json::to_string(mech)?],
            )?;
        }

        for src in [
            dataset.comps.first().map(|c| c.source_url.as_str()),
            dataset.items.first().map(|i| i.source_url.as_str()),
            dataset.augments.first().map(|a| a.source_url.as_str()),
        ]
        .into_iter()
        .flatten()
        {
            if !src.is_empty() {
                tx.execute(
                    "INSERT OR REPLACE INTO sources(patch,source_url,fetched_at) VALUES (?1,?2,?3)",
                    params![dataset.patch, src, dataset.fetched_at],
                )?;
            }
        }

        tx.execute(
            "UPDATE fetch_history SET finished_at=?1,success=1,patch=?2,message=?3 WHERE id=?4",
            params![
                Utc::now().to_rfc3339(),
                dataset.patch,
                format!(
                    "{} comps, {} champions, {} traits, {} items, {} augments, {} recipes",
                    dataset.comps.len(),
                    dataset.champions.len(),
                    dataset.traits.len(),
                    dataset.items.len(),
                    dataset.augments.len(),
                    dataset.recipes.len()
                ),
                fetch_id
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn status(&self) -> Result<StoreStatus> {
        let conn = self.connection.lock().unwrap();
        let active = conn
            .query_row(
                "SELECT patch,set_number,fetched_at FROM patches WHERE is_active=1 LIMIT 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((patch, set_number, updated_at)) = active else {
            return Ok(StoreStatus {
                stale: true,
                recipe_count: verified_set19_base_recipes().len(),
                ..Default::default()
            });
        };
        let count = |table: &str| -> Result<usize> {
            let sql = format!("SELECT COUNT(*) FROM {table} WHERE patch=?1");
            Ok(conn.query_row(&sql, [&patch], |row| row.get::<_, i64>(0))? as usize)
        };
        let stale = DateTime::parse_from_rfc3339(&updated_at)
            .map(|dt| Utc::now().signed_duration_since(dt.with_timezone(&Utc)) > Duration::hours(12))
            .unwrap_or(true);
        let db_recipes = count("item_recipes").unwrap_or(0);
        let comp_count = count("comps")?;
        let item_count = count("items")?;
        let augment_count = count("augments")?;
        let champion_count = count("champion_catalog").unwrap_or(0);
        let trait_count = count("trait_catalog").unwrap_or(0);
        Ok(StoreStatus {
            patch: Some(patch),
            set_number: Some(set_number),
            updated_at: Some(updated_at),
            stale,
            comp_count,
            item_count,
            augment_count,
            recipe_count: db_recipes.max(verified_set19_base_recipes().len()),
            champion_count,
            trait_count,
        })
    }

    fn active_patch(conn: &Connection) -> Result<String> {
        conn.query_row(
            "SELECT patch FROM patches WHERE is_active=1 LIMIT 1",
            [],
            |row| row.get(0),
        )
        .context("No active patch dataset in KnowledgeStore")
    }

    pub fn list_comps(&self) -> Result<Vec<CompGuide>> {
        let conn = self.connection.lock().unwrap();
        let Ok(patch) = Self::active_patch(&conn) else {
            return Ok(Vec::new());
        };
        let mut stmt = conn.prepare(
            "SELECT data_json FROM comps WHERE patch=?1 ORDER BY CASE tier WHEN 'S' THEN 0 WHEN 'A' THEN 1 WHEN 'B' THEN 2 WHEN 'C' THEN 3 ELSE 4 END, name",
        )?;
        let rows = stmt.query_map([patch], |row| row.get::<_, String>(0))?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }

    pub fn list_items(&self) -> Result<Vec<ItemMeta>> {
        let conn = self.connection.lock().unwrap();
        let Ok(patch) = Self::active_patch(&conn) else {
            return Ok(Vec::new());
        };
        let mut stmt = conn.prepare(
            "SELECT data_json FROM items WHERE patch=?1 ORDER BY CASE tier WHEN 'S' THEN 0 WHEN 'A' THEN 1 WHEN 'B' THEN 2 WHEN 'C' THEN 3 ELSE 4 END, name",
        )?;
        let rows = stmt.query_map([patch], |row| row.get::<_, String>(0))?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }

    pub fn list_augments(&self, stage: Option<&str>) -> Result<Vec<AugmentMeta>> {
        let conn = self.connection.lock().unwrap();
        let Ok(patch) = Self::active_patch(&conn) else {
            return Ok(Vec::new());
        };
        let requested = stage.unwrap_or("All");
        let mut stmt = conn.prepare(
            "SELECT data_json FROM augments WHERE patch=?1 AND stage=?2 ORDER BY augment_tier, CASE tier WHEN 'S' THEN 0 WHEN 'A' THEN 1 WHEN 'B' THEN 2 ELSE 3 END, name",
        )?;
        let rows = stmt.query_map(params![patch, requested], |row| row.get::<_, String>(0))?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }

    pub fn list_champions(&self) -> Result<Vec<ChampionCatalogEntry>> {
        let conn = self.connection.lock().unwrap();
        let Ok(patch) = Self::active_patch(&conn) else {
            return Ok(Vec::new());
        };
        let mut stmt = conn.prepare(
            "SELECT data_json FROM champion_catalog WHERE patch=?1 ORDER BY cost ASC, name ASC",
        )?;
        let rows = stmt.query_map([patch], |row| row.get::<_, String>(0))?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }

    pub fn list_traits(&self) -> Result<Vec<TraitCatalogEntry>> {
        let conn = self.connection.lock().unwrap();
        let Ok(patch) = Self::active_patch(&conn) else {
            return Ok(Vec::new());
        };
        let mut stmt =
            conn.prepare("SELECT data_json FROM trait_catalog WHERE patch=?1 ORDER BY name ASC")?;
        let rows = stmt.query_map([patch], |row| row.get::<_, String>(0))?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }

    pub fn load_mechanics_tables(&self) -> Result<SetMechanicsTables> {
        let conn = self.connection.lock().unwrap();
        let Ok(patch) = Self::active_patch(&conn) else {
            return Ok(SetMechanicsTables::default());
        };
        let raw_opt: Option<String> = conn
            .query_row(
                "SELECT data_json FROM set_mechanics WHERE patch=?1",
                [patch],
                |row| row.get(0),
            )
            .optional()?;
        match raw_opt {
            Some(js) => Ok(serde_json::from_str(&js)?),
            None => Ok(SetMechanicsTables::default()),
        }
    }

    pub fn load_asset_catalog(&self) -> Result<AssetCatalog> {
        let status = self.status()?;
        let champions = self.list_champions()?;
        let traits = self.list_traits()?;
        let items = self.list_items()?;

        // Deduplicate augments by api_name preferring `stage == "All"`
        let augments = {
            let conn = self.connection.lock().unwrap();
            if let Ok(patch) = Self::active_patch(&conn) {
                let mut stmt = conn.prepare(
                    "SELECT stage, data_json FROM augments WHERE patch=?1 ORDER BY CASE stage WHEN 'All' THEN 0 ELSE 1 END, augment_tier, name",
                )?;
                let rows = stmt.query_map([patch], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                let mut by_api: BTreeMap<String, AugmentMeta> = BTreeMap::new();
                for r in rows {
                    let (_, js) = r?;
                    let meta: AugmentMeta = serde_json::from_str(&js)?;
                    by_api.entry(meta.api_name.clone()).or_insert(meta);
                }
                let mut list: Vec<AugmentMeta> = by_api.into_values().collect();
                list.sort_by(|a, b| a.augment_tier.cmp(&b.augment_tier).then_with(|| a.name.cmp(&b.name)));
                list
            } else {
                Vec::new()
            }
        };

        Ok(AssetCatalog {
            set_number: status.set_number,
            patch: status.patch,
            champions,
            traits,
            items,
            augments,
        })
    }

    pub fn recipe_book(&self) -> RecipeBook {
        let conn = self.connection.lock().unwrap();
        let Ok(patch) = Self::active_patch(&conn) else {
            return RecipeBook::default();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT result_api_name,result_name,component_a,component_b,is_emblem,granted_trait,provenance FROM item_recipes WHERE patch=?1",
        ) else {
            return RecipeBook::default();
        };
        let rows = stmt
            .query_map([patch], |row| {
                Ok(ItemRecipe {
                    result_api_name: row.get(0)?,
                    result_name: row.get(1)?,
                    component_a: row.get(2)?,
                    component_b: row.get(3)?,
                    is_emblem: row.get::<_, i32>(4)? != 0,
                    granted_trait: row.get(5)?,
                    provenance: row.get(6)?,
                })
            })
            .ok();
        let live: Vec<ItemRecipe> = rows
            .map(|iter| iter.filter_map(Result::ok).collect())
            .unwrap_or_default();
        RecipeBook::from_recipes(live)
    }
}

fn insert_comp(tx: &Transaction<'_>, comp: &CompGuide) -> Result<()> {
    tx.execute(
        "INSERT OR REPLACE INTO comps(patch,slug,set_number,name,tier,playstyle,difficulty,data_json,source_url,fetched_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![
            comp.patch,
            comp.slug,
            comp.set_number,
            comp.name,
            comp.tier,
            comp.playstyle,
            comp.difficulty,
            serde_json::to_string(comp)?,
            comp.source_url,
            comp.fetched_at
        ],
    )?;
    tx.execute(
        "DELETE FROM comp_units WHERE patch=?1 AND comp_slug=?2",
        params![comp.patch, comp.slug],
    )?;
    for (role, units) in [
        ("core", &comp.core_units),
        ("early", &comp.early_units),
        ("optional", &comp.optional_units),
    ] {
        for unit in units {
            tx.execute(
                "INSERT OR REPLACE INTO comp_units(patch,comp_slug,api_name,name,role,stars,items_json) VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![
                    comp.patch,
                    comp.slug,
                    unit.api_name,
                    unit.name,
                    role,
                    unit.stars,
                    serde_json::to_string(&unit.items)?
                ],
            )?;
        }
    }
    tx.execute(
        "DELETE FROM comp_items WHERE patch=?1 AND comp_slug=?2",
        params![comp.patch, comp.slug],
    )?;
    for (idx, item) in comp.item_priority.iter().enumerate() {
        tx.execute(
            "INSERT INTO comp_items(patch,comp_slug,holder,priority_index,items_json) VALUES (?1,?2,?3,?4,?5)",
            params![
                comp.patch,
                comp.slug,
                item.holder,
                idx,
                serde_json::to_string(&item.items)?
            ],
        )?;
    }
    tx.execute(
        "DELETE FROM comp_augments WHERE patch=?1 AND comp_slug=?2",
        params![comp.patch, comp.slug],
    )?;
    for (idx, api_name) in comp.augment_api_names.iter().enumerate() {
        let name = comp
            .augments
            .get(idx)
            .cloned()
            .unwrap_or_else(|| api_name.clone());
        tx.execute(
            "INSERT INTO comp_augments(patch,comp_slug,api_name,name,priority_index) VALUES (?1,?2,?3,?4,?5)",
            params![comp.patch, comp.slug, api_name, name, idx],
        )?;
    }
    tx.execute(
        "DELETE FROM stage_guides WHERE patch=?1 AND comp_slug=?2",
        params![comp.patch, comp.slug],
    )?;
    for (stage, instructions) in [
        ("Stage 2", &comp.stage_2),
        ("Stage 3", &comp.stage_3),
        ("Stage 4", &comp.stage_4),
    ] {
        tx.execute(
            "INSERT INTO stage_guides(patch,comp_slug,stage,instructions) VALUES (?1,?2,?3,?4)",
            params![comp.patch, comp.slug, stage, instructions],
        )?;
    }
    Ok(())
}
