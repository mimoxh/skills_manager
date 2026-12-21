use crate::{
    error::AppResult,
    models::{
        CatalogFilters, CatalogInstallStatus, CatalogRefreshStatus, CatalogSafetyMode,
        CatalogSearchResult, CatalogSkill, CatalogSort, CatalogSource,
    },
};
use rusqlite::{Connection, params};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

#[derive(Clone)]
pub struct CatalogIndex {
    db_path: PathBuf,
}

pub struct RefreshStatePatch<'a> {
    pub source_id: &'a str,
    pub safety_mode: CatalogSafetyMode,
    pub cursor: Option<&'a str>,
    pub fetched_count: usize,
    pub generation: i64,
    pub is_running: bool,
    pub is_complete: bool,
    pub last_error: Option<&'a str>,
}

const SKILL_SELECT_COLUMNS: &str = "id, name, source_id, source_name, source_icon, source_path, relative_path, description, tags_json, supported_agents_json, published_at, updated_at, download_count, install_count, has_skill_md, has_scripts, has_references, has_assets";

/// 将 catalog_skills 一行映射为 CatalogSkill，并依据已安装集合标记 install_status。
fn map_row(
    row: &rusqlite::Row,
    source_id: &str,
    installed_titles: &HashSet<String>,
    installed_slugs: &HashSet<String>,
) -> rusqlite::Result<CatalogSkill> {
    let tags_json: String = row.get(8)?;
    let supported_agents_json: String = row.get(9)?;
    let name: String = row.get(1)?;
    let relative_path: String = row.get(6)?;
    let install_status = if if source_id == "clawhub" {
        installed_slugs.contains(&relative_path.trim().to_lowercase())
    } else {
        installed_titles.contains(&name.trim().to_lowercase())
    } {
        CatalogInstallStatus::Installed
    } else {
        CatalogInstallStatus::NotInstalled
    };
    Ok(CatalogSkill {
        id: row.get(0)?,
        name,
        source_id: row.get(2)?,
        source_name: row.get(3)?,
        source_icon: row.get(4)?,
        source_path: row.get(5)?,
        relative_path,
        description: row.get(7)?,
        tags: serde_json::from_str(&tags_json).unwrap_or_default(),
        supported_agents: serde_json::from_str(&supported_agents_json).unwrap_or_default(),
        published_at: row.get(10)?,
        updated_at: row.get(11)?,
        download_count: row.get::<_, Option<i64>>(12)?.map(|value| value as u64),
        install_count: row.get::<_, Option<i64>>(13)?.map(|value| value as u64),
        has_skill_md: row.get::<_, i64>(14)? != 0,
        has_scripts: row.get::<_, i64>(15)? != 0,
        has_references: row.get::<_, i64>(16)? != 0,
        has_assets: row.get::<_, i64>(17)? != 0,
        install_status,
    })
}

impl CatalogIndex {
    pub fn new(data_dir: &Path) -> AppResult<Self> {
        std::fs::create_dir_all(data_dir)?;
        Ok(Self {
            db_path: data_dir.join("catalog-index.sqlite"),
        })
    }

    fn connect(&self) -> AppResult<Connection> {
        let conn = Connection::open(&self.db_path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let _ = conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;");
        Ok(conn)
    }

    fn connect_initialized(&self) -> AppResult<Connection> {
        let conn = self.connect()?;
        Self::init_with_conn(&conn)?;
        Ok(conn)
    }

    fn init_with_conn(conn: &Connection) -> AppResult<()> {
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS catalog_skills (
                source_id TEXT NOT NULL,
                safety_mode TEXT NOT NULL,
                slug TEXT NOT NULL,
                id TEXT NOT NULL,
                name TEXT NOT NULL,
                source_name TEXT NOT NULL,
                source_icon TEXT NOT NULL,
                source_path TEXT NOT NULL,
                relative_path TEXT NOT NULL,
                description TEXT,
                tags_json TEXT NOT NULL,
                supported_agents_json TEXT NOT NULL,
                published_at TEXT,
                updated_at TEXT,
                download_count INTEGER,
                install_count INTEGER,
                has_skill_md INTEGER NOT NULL,
                has_scripts INTEGER NOT NULL,
                has_references INTEGER NOT NULL,
                has_assets INTEGER NOT NULL,
                generation INTEGER NOT NULL,
                PRIMARY KEY (source_id, safety_mode, slug)
            );
            CREATE INDEX IF NOT EXISTS idx_catalog_skills_source_mode_name
                ON catalog_skills(source_id, safety_mode, name);
            CREATE INDEX IF NOT EXISTS idx_catalog_skills_source_mode_downloads
                ON catalog_skills(source_id, safety_mode, download_count);
            CREATE TABLE IF NOT EXISTS catalog_refresh_state (
                source_id TEXT NOT NULL,
                safety_mode TEXT NOT NULL,
                next_cursor TEXT,
                fetched_count INTEGER NOT NULL DEFAULT 0,
                generation INTEGER NOT NULL DEFAULT 0,
                is_running INTEGER NOT NULL DEFAULT 0,
                is_complete INTEGER NOT NULL DEFAULT 0,
                last_error TEXT,
                updated_at TEXT,
                PRIMARY KEY (source_id, safety_mode)
            );
            "#,
        )?;
        Ok(())
    }

    pub fn begin_refresh(&self, source_id: &str, safety_mode: CatalogSafetyMode) -> AppResult<i64> {
        let current = self.refresh_status(source_id, safety_mode)?;
        let generation = if current.is_complete {
            current.generation + 1
        } else {
            current.generation.max(1)
        };
        self.save_refresh_state(RefreshStatePatch {
            source_id,
            safety_mode,
            cursor: if current.is_complete {
                None
            } else {
                current.next_cursor.as_deref()
            },
            fetched_count: if current.is_complete {
                0
            } else {
                current.fetched_count
            },
            generation,
            is_running: true,
            is_complete: false,
            last_error: None,
        })?;
        Ok(generation)
    }

    pub fn save_refresh_state(&self, patch: RefreshStatePatch<'_>) -> AppResult<()> {
        let conn = self.connect_initialized()?;
        self.save_refresh_state_with_conn(&conn, patch)
    }

    /// 用给定连接写入刷新状态（供 finish_refresh 在同一事务内复用）。
    fn save_refresh_state_with_conn(
        &self,
        conn: &Connection,
        patch: RefreshStatePatch<'_>,
    ) -> AppResult<()> {
        conn.execute(
            r#"
            INSERT INTO catalog_refresh_state
                (source_id, safety_mode, next_cursor, fetched_count, generation, is_running, is_complete, last_error, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
            ON CONFLICT(source_id, safety_mode) DO UPDATE SET
                next_cursor=excluded.next_cursor,
                fetched_count=excluded.fetched_count,
                generation=excluded.generation,
                is_running=excluded.is_running,
                is_complete=excluded.is_complete,
                last_error=excluded.last_error,
                updated_at=excluded.updated_at
            "#,
            params![
                patch.source_id,
                patch.safety_mode.as_str(),
                patch.cursor,
                patch.fetched_count as i64,
                patch.generation,
                patch.is_running as i64,
                patch.is_complete as i64,
                patch.last_error,
                chrono::Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn refresh_status(
        &self,
        source_id: &str,
        safety_mode: CatalogSafetyMode,
    ) -> AppResult<CatalogRefreshStatus> {
        if !self.db_path.exists() {
            return Ok(CatalogRefreshStatus {
                source_id: source_id.to_string(),
                safety_mode,
                is_running: false,
                is_complete: false,
                fetched_count: 0,
                next_cursor: None,
                generation: 0,
                last_error: None,
                updated_at: None,
            });
        }
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            r#"
            SELECT next_cursor, fetched_count, generation, is_running, is_complete, last_error, updated_at
            FROM catalog_refresh_state
            WHERE source_id = ?1 AND safety_mode = ?2
            "#,
        )?;
        let mut rows = stmt.query(params![source_id, safety_mode.as_str()])?;
        if let Some(row) = rows.next()? {
            return Ok(CatalogRefreshStatus {
                source_id: source_id.to_string(),
                safety_mode,
                is_running: row.get::<_, i64>(3)? != 0,
                is_complete: row.get::<_, i64>(4)? != 0,
                fetched_count: row.get::<_, i64>(1)? as usize,
                next_cursor: row.get(0)?,
                generation: row.get(2)?,
                last_error: row.get(5)?,
                updated_at: row.get(6)?,
            });
        }
        Ok(CatalogRefreshStatus {
            source_id: source_id.to_string(),
            safety_mode,
            is_running: false,
            is_complete: false,
            fetched_count: 0,
            next_cursor: None,
            generation: 0,
            last_error: None,
            updated_at: None,
        })
    }

    pub fn upsert_skills(
        &self,
        source_id: &str,
        safety_mode: CatalogSafetyMode,
        generation: i64,
        skills: &[CatalogSkill],
    ) -> AppResult<()> {
        let mut conn = self.connect_initialized()?;
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                r#"
                INSERT INTO catalog_skills (
                    source_id, safety_mode, slug, id, name, source_name, source_icon,
                    source_path, relative_path, description, tags_json, supported_agents_json,
                    published_at, updated_at, download_count, install_count, has_skill_md,
                    has_scripts, has_references, has_assets, generation
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)
                ON CONFLICT(source_id, safety_mode, slug) DO UPDATE SET
                    id=excluded.id,
                    name=excluded.name,
                    source_name=excluded.source_name,
                    source_icon=excluded.source_icon,
                    source_path=excluded.source_path,
                    relative_path=excluded.relative_path,
                    description=excluded.description,
                    tags_json=excluded.tags_json,
                    supported_agents_json=excluded.supported_agents_json,
                    published_at=excluded.published_at,
                    updated_at=excluded.updated_at,
                    download_count=excluded.download_count,
                    install_count=excluded.install_count,
                    has_skill_md=excluded.has_skill_md,
                    has_scripts=excluded.has_scripts,
                    has_references=excluded.has_references,
                    has_assets=excluded.has_assets,
                    generation=excluded.generation
                "#,
            )?;
            for skill in skills {
                stmt.execute(params![
                    source_id,
                    safety_mode.as_str(),
                    skill.relative_path,
                    skill.id,
                    skill.name,
                    skill.source_name,
                    skill.source_icon,
                    skill.source_path,
                    skill.relative_path,
                    skill.description,
                    serde_json::to_string(&skill.tags)?,
                    serde_json::to_string(&skill.supported_agents)?,
                    skill.published_at,
                    skill.updated_at,
                    skill.download_count.map(|value| value as i64),
                    skill.install_count.map(|value| value as i64),
                    skill.has_skill_md as i64,
                    skill.has_scripts as i64,
                    skill.has_references as i64,
                    skill.has_assets as i64,
                    generation,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn finish_refresh(
        &self,
        source_id: &str,
        safety_mode: CatalogSafetyMode,
        generation: i64,
        fetched_count: usize,
    ) -> AppResult<()> {
        // DELETE 与状态写入放在同一事务，避免数据已删但状态未置 complete 的中间态
        let mut conn = self.connect_initialized()?;
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM catalog_skills WHERE source_id = ?1 AND safety_mode = ?2 AND generation <> ?3",
            params![source_id, safety_mode.as_str(), generation],
        )?;
        self.save_refresh_state_with_conn(&tx, RefreshStatePatch {
            source_id,
            safety_mode,
            cursor: None,
            fetched_count,
            generation,
            is_running: false,
            is_complete: true,
            last_error: None,
        })?;
        tx.commit()?;
        Ok(())
    }

    pub fn count(&self, source_id: &str, safety_mode: CatalogSafetyMode) -> AppResult<usize> {
        if !self.db_path.exists() {
            return Ok(0);
        }
        let conn = self.connect()?;
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM catalog_skills WHERE source_id = ?1 AND safety_mode = ?2",
            params![source_id, safety_mode.as_str()],
            |row| row.get(0),
        )?;
        Ok(count as usize)
    }

    pub fn query(
        &self,
        source: &CatalogSource,
        query: &str,
        sort: CatalogSort,
        filters: &CatalogFilters,
        installed_titles: &HashSet<String>,
        installed_slugs: &HashSet<String>,
        page: usize,
        page_size: usize,
    ) -> AppResult<CatalogSearchResult> {
        let page = page.max(1);
        // usize::MAX 表示"取全量"（与内存分页 page_catalog_skills 语义一致），其余 clamp 到 500
        let page_size = if page_size == usize::MAX {
            usize::MAX
        } else {
            page_size.clamp(1, 500)
        };
        let offset = page.saturating_sub(1).saturating_mul(page_size);
        if !self.db_path.exists() {
            return Ok(CatalogSearchResult {
                has_more: false,
                items: Vec::new(),
                total: 0,
                page,
                page_size,
            });
        }
        let conn = self.connect()?;
        let mut clauses = vec!["source_id = ?".to_string(), "safety_mode = ?".to_string()];
        let mut values = vec![
            rusqlite::types::Value::Text(source.id.clone()),
            rusqlite::types::Value::Text(filters.safety_mode.as_str().to_string()),
        ];
        if !filters.source_ids.is_empty() && !filters.source_ids.contains(&source.id) {
            clauses.push("1 = 0".to_string());
        }
        let q = query.trim().to_ascii_lowercase();
        if !q.is_empty() {
            clauses.push("(lower(name) LIKE ? OR lower(description) LIKE ? OR lower(relative_path) LIKE ? OR lower(tags_json) LIKE ?)".to_string());
            let pattern = format!("%{}%", q);
            for _ in 0..4 {
                values.push(rusqlite::types::Value::Text(pattern.clone()));
            }
        }
        if let Some(has_data) = filters.has_download_data {
            clauses.push(if has_data {
                "(download_count IS NOT NULL OR install_count IS NOT NULL)".to_string()
            } else {
                "(download_count IS NULL AND install_count IS NULL)".to_string()
            });
        }
        if let Some(days) = filters.time_window_days {
            let cutoff = chrono::Utc::now() - chrono::Duration::days(days);
            clauses.push("(updated_at IS NOT NULL AND updated_at >= ?)".to_string());
            values.push(rusqlite::types::Value::Text(cutoff.to_rfc3339()));
        }
        if !filters.install_statuses.is_empty() {
            let wants_installed = filters
                .install_statuses
                .contains(&CatalogInstallStatus::Installed);
            let wants_not_installed = filters
                .install_statuses
                .contains(&CatalogInstallStatus::NotInstalled);

            let installed_values = if source.id == "clawhub" {
                installed_slugs
            } else {
                installed_titles
            };
            let installed_column = if source.id == "clawhub" {
                "lower(relative_path)"
            } else {
                "lower(name)"
            };

            match (
                wants_installed,
                wants_not_installed,
                installed_values.is_empty(),
            ) {
                (true, false, true) => clauses.push("1 = 0".to_string()),
                (true, false, false) => {
                    clauses.push(format!(
                        "{installed_column} IN ({})",
                        installed_values
                            .iter()
                            .map(|_| "?")
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                    for value in installed_values {
                        values.push(rusqlite::types::Value::Text(value.clone()));
                    }
                }
                (false, true, false) => {
                    clauses.push(format!(
                        "{installed_column} NOT IN ({})",
                        installed_values
                            .iter()
                            .map(|_| "?")
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                    for value in installed_values {
                        values.push(rusqlite::types::Value::Text(value.clone()));
                    }
                }
                (false, false, _) => clauses.push("1 = 0".to_string()),
                _ => {}
            }
        }
        if !filters.agent_types.is_empty() {
            clauses.push(format!(
                "({})",
                filters
                    .agent_types
                    .iter()
                    .map(|_| "supported_agents_json LIKE ?")
                    .collect::<Vec<_>>()
                    .join(" OR ")
            ));
            for agent in &filters.agent_types {
                values.push(rusqlite::types::Value::Text(format!("%{}%", agent)));
            }
        }
        if !filters.content_capabilities.is_empty() {
            for capability in &filters.content_capabilities {
                match capability.as_str() {
                    "scripts" => clauses.push("has_scripts = 1".to_string()),
                    "references" => clauses.push("has_references = 1".to_string()),
                    "assets" => clauses.push("has_assets = 1".to_string()),
                    "skillMdOnly" => clauses.push(
                        "(has_skill_md = 1 AND has_scripts = 0 AND has_references = 0 AND has_assets = 0)"
                            .to_string(),
                    ),
                    _ => {}
                }
            }
        }
        let where_sql = clauses.join(" AND ");
        let total_sql = format!("SELECT COUNT(*) FROM catalog_skills WHERE {where_sql}");
        let total: i64 = conn.query_row(
            &total_sql,
            rusqlite::params_from_iter(values.clone()),
            |row| row.get(0),
        )?;
        let order_sql = match sort {
            CatalogSort::Downloads => "COALESCE(download_count, install_count, -1) DESC, name ASC",
            CatalogSort::PublishedDesc => "published_at IS NULL ASC, published_at DESC, name ASC",
            CatalogSort::UpdatedDesc => "updated_at IS NULL ASC, updated_at DESC, name ASC",
            CatalogSort::Source => "source_name ASC, name ASC",
        };
        let query_sql = if page_size == usize::MAX {
            format!(
                "SELECT {SKILL_SELECT_COLUMNS} FROM catalog_skills WHERE {where_sql} ORDER BY {order_sql}"
            )
        } else {
            format!(
                "SELECT {SKILL_SELECT_COLUMNS} FROM catalog_skills WHERE {where_sql} ORDER BY {order_sql} LIMIT ? OFFSET ?"
            )
        };
        if page_size != usize::MAX {
            values.push(rusqlite::types::Value::Integer(page_size as i64));
            values.push(rusqlite::types::Value::Integer(offset as i64));
        }
        let mut stmt = conn.prepare(&query_sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(values), |row| {
            map_row(row, &source.id, installed_titles, installed_slugs)
        })?;
        let items = rows.collect::<Result<Vec<_>, _>>()?;
        Ok(CatalogSearchResult {
            has_more: offset + items.len() < total as usize,
            items,
            total: total as usize,
            page,
            page_size,
        })
    }

    /// 按完整 id（如 `clawhub::{slug}`）跨 safety_mode 直接查找单个技能，避免受分页窗口限制。
    pub fn find_by_id(&self, source_id: &str, id: &str) -> AppResult<Option<CatalogSkill>> {
        if !self.db_path.exists() {
            return Ok(None);
        }
        let conn = self.connect()?;
        let query_sql = format!(
            "SELECT {SKILL_SELECT_COLUMNS} FROM catalog_skills WHERE source_id = ? AND id = ? ORDER BY safety_mode LIMIT 1"
        );
        let mut stmt = conn.prepare(&query_sql)?;
        let mut rows = stmt.query_map(params![source_id, id], |row| {
            map_row(row, source_id, &HashSet::new(), &HashSet::new())
        })?;
        rows.next().transpose().map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use crate::{
        catalog_index::{CatalogIndex, RefreshStatePatch},
        catalog_refresh::built_in_catalog_sources_for_test,
        models::{CatalogFilters, CatalogSafetyMode, CatalogSkill, CatalogSort, CatalogSource},
    };

    fn clawhub_source() -> CatalogSource {
        built_in_catalog_sources_for_test()
            .into_iter()
            .find(|source| source.id == "clawhub")
            .unwrap()
    }

    fn skill(slug: &str, downloads: u64) -> CatalogSkill {
        let source = clawhub_source();
        CatalogSkill {
            id: format!("clawhub::{slug}"),
            name: format!("Skill {slug}"),
            source_id: source.id.clone(),
            source_name: source.name.clone(),
            source_icon: source.icon.clone(),
            source_path: format!("clawhub://{slug}"),
            relative_path: slug.to_string(),
            description: Some(format!("Description {slug}")),
            tags: vec!["test".to_string()],
            supported_agents: vec!["openclaw".to_string()],
            published_at: Some(format!("2026-01-{downloads:02}T00:00:00Z")),
            updated_at: Some(format!("2026-02-{downloads:02}T00:00:00Z")),
            download_count: Some(downloads),
            install_count: Some(downloads + 10),
            has_skill_md: true,
            has_scripts: false,
            has_references: false,
            has_assets: false,
            install_status: crate::models::CatalogInstallStatus::NotInstalled,
        }
    }

    fn named_skill(slug: &str, name: &str, downloads: u64) -> CatalogSkill {
        CatalogSkill {
            name: name.to_string(),
            ..skill(slug, downloads)
        }
    }

    #[test]
    fn indexes_and_pages_clawhub_skills_without_loading_everything() {
        let dir = tempfile::tempdir().unwrap();
        let index = CatalogIndex::new(dir.path()).unwrap();
        index
            .begin_refresh("clawhub", CatalogSafetyMode::All)
            .unwrap();
        index
            .upsert_skills(
                "clawhub",
                CatalogSafetyMode::All,
                1,
                &(0..250)
                    .map(|i| skill(&format!("skill-{i:03}"), i as u64))
                    .collect::<Vec<_>>(),
            )
            .unwrap();

        let result = index
            .query(
                &clawhub_source(),
                "",
                CatalogSort::Downloads,
                &CatalogFilters::default(),
                &HashSet::new(),
                &HashSet::new(),
                2,
                100,
            )
            .unwrap();

        assert_eq!(result.total, 250);
        assert_eq!(result.items.len(), 100);
        assert_eq!(result.page, 2);
        assert!(result.has_more);
    }

    #[test]
    fn stores_refresh_cursor_for_resume() {
        let dir = tempfile::tempdir().unwrap();
        let index = CatalogIndex::new(dir.path()).unwrap();
        let generation = index
            .begin_refresh("clawhub", CatalogSafetyMode::All)
            .unwrap();
        index
            .save_refresh_state(RefreshStatePatch {
                source_id: "clawhub",
                safety_mode: CatalogSafetyMode::All,
                cursor: Some("cursor-2"),
                fetched_count: 400,
                generation,
                is_running: false,
                is_complete: false,
                last_error: Some("network"),
            })
            .unwrap();

        let status = index
            .refresh_status("clawhub", CatalogSafetyMode::All)
            .unwrap();

        assert_eq!(status.next_cursor, Some("cursor-2".to_string()));
        assert_eq!(status.fetched_count, 400);
        assert!(!status.is_complete);
        assert_eq!(status.last_error, Some("network".to_string()));
    }

    #[test]
    fn keeps_all_and_non_suspicious_indexes_separate() {
        let dir = tempfile::tempdir().unwrap();
        let index = CatalogIndex::new(dir.path()).unwrap();
        index
            .upsert_skills("clawhub", CatalogSafetyMode::All, 1, &[skill("all", 1)])
            .unwrap();
        index
            .upsert_skills(
                "clawhub",
                CatalogSafetyMode::NonSuspicious,
                2,
                &[skill("safe", 2)],
            )
            .unwrap();

        let mut filters = CatalogFilters::default();
        filters.safety_mode = CatalogSafetyMode::All;
        let all = index
            .query(
                &clawhub_source(),
                "",
                CatalogSort::Source,
                &filters,
                &HashSet::new(),
                &HashSet::new(),
                1,
                100,
            )
            .unwrap();
        filters.safety_mode = CatalogSafetyMode::NonSuspicious;
        let safe = index
            .query(
                &clawhub_source(),
                "",
                CatalogSort::Source,
                &filters,
                &HashSet::new(),
                &HashSet::new(),
                1,
                100,
            )
            .unwrap();

        assert_eq!(all.items[0].relative_path, "all");
        assert_eq!(safe.items[0].relative_path, "safe");
    }

    #[test]
    fn installed_filter_matches_clawhub_slug_before_duplicate_name() {
        let dir = tempfile::tempdir().unwrap();
        let index = CatalogIndex::new(dir.path()).unwrap();
        index
            .upsert_skills(
                "clawhub",
                CatalogSafetyMode::All,
                1,
                &[
                    named_skill("pdf", "Pdf", 10),
                    named_skill("invoice-fraud-detection-pdf", "Pdf", 9),
                ],
            )
            .unwrap();

        let mut filters = CatalogFilters::default();
        filters.install_statuses = vec![crate::models::CatalogInstallStatus::Installed];
        let installed = index
            .query(
                &clawhub_source(),
                "",
                CatalogSort::Source,
                &filters,
                &HashSet::from(["pdf".to_string()]),
                &HashSet::from(["pdf".to_string()]),
                1,
                100,
            )
            .unwrap();

        assert_eq!(installed.total, 1);
        assert_eq!(installed.items[0].relative_path, "pdf");

        filters.install_statuses = vec![crate::models::CatalogInstallStatus::NotInstalled];
        let not_installed = index
            .query(
                &clawhub_source(),
                "",
                CatalogSort::Source,
                &filters,
                &HashSet::from(["pdf".to_string()]),
                &HashSet::from(["pdf".to_string()]),
                1,
                100,
            )
            .unwrap();

        assert_eq!(not_installed.total, 1);
        assert_eq!(
            not_installed.items[0].relative_path,
            "invoice-fraud-detection-pdf"
        );
    }
}
