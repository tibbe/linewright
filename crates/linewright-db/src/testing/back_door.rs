//! Direct SQLite access for test and `serve-fake` seeding back doors.

use std::path::Path;

use anyhow::Result;
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteConnectOptions;

/// Opens `work_dir/linewright.db` directly for back-door test setup.
pub async fn back_door(work_dir: &Path) -> SqlitePool {
    let options = SqliteConnectOptions::new()
        .filename(work_dir.join("linewright.db"))
        .foreign_keys(true)
        .busy_timeout(std::time::Duration::from_secs(5));
    SqlitePool::connect_with(options)
        .await
        .unwrap_or_else(|e| panic!("opening the database: {e}"))
}

/// A back-door connection to `work_dir/linewright.db` that bypasses schema
/// checks and migrations.
#[derive(Clone, Debug)]
pub struct BackDoor {
    pool: SqlitePool,
}

impl BackDoor {
    /// Opens `work_dir/linewright.db`.
    pub async fn open(work_dir: &Path) -> Result<BackDoor> {
        let options = SqliteConnectOptions::new()
            .filename(work_dir.join("linewright.db"))
            .busy_timeout(std::time::Duration::from_secs(5));
        let pool = SqlitePool::connect_with(options).await?;
        Ok(BackDoor { pool })
    }

    /// Executes a SQL statement with no bound parameters.
    pub async fn execute(&self, sql: &str) -> Result<()> {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Executes a raw SQL script (possibly multiple statements).
    pub async fn raw_sql(&self, sql: &str) -> Result<()> {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Executes a SQL statement binding a single string parameter.
    pub async fn execute_str(&self, sql: &str, value: &str) -> Result<()> {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(value)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Executes a SQL statement binding a single integer parameter.
    pub async fn execute_i64(&self, sql: &str, value: i64) -> Result<()> {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(value)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Executes a SQL statement binding two strings.
    pub async fn execute_str_str(&self, sql: &str, a: &str, b: &str) -> Result<()> {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(a)
            .bind(b)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Executes a SQL statement binding an integer and a string.
    pub async fn execute_i64_str(&self, sql: &str, a: i64, b: &str) -> Result<()> {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(a)
            .bind(b)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Executes a SQL statement binding a string and an integer.
    pub async fn execute_str_i64(&self, sql: &str, a: &str, b: i64) -> Result<()> {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(a)
            .bind(b)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Executes a SQL statement binding two integers.
    pub async fn execute_i64_i64(&self, sql: &str, a: i64, b: i64) -> Result<()> {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(a)
            .bind(b)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Queries a single `u32` scalar.
    pub async fn scalar_u32(&self, sql: &str) -> Result<u32> {
        Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .fetch_one(&self.pool)
            .await?)
    }

    /// Queries an optional `String` scalar.
    pub async fn scalar_opt_string(&self, sql: &str) -> Result<Option<String>> {
        Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .fetch_optional(&self.pool)
            .await?)
    }

    /// Queries a single `i64` scalar binding one string.
    pub async fn scalar_i64_by_str(&self, sql: &str, value: &str) -> Result<i64> {
        Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .bind(value)
            .fetch_one(&self.pool)
            .await?)
    }

    /// Queries optional `i64` values from a single-column query.
    pub async fn column_opt_i64(&self, sql: &str) -> Result<Vec<Option<i64>>> {
        Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .fetch_all(&self.pool)
            .await?)
    }

    /// Queries all rows from `environments`.
    pub async fn environment_rows(&self) -> Result<Vec<(String, i64, String, String, String)>> {
        Ok(
            sqlx::query_as(
                "SELECT dir, build, built_from, built_at, fingerprint FROM environments",
            )
            .fetch_all(&self.pool)
            .await?,
        )
    }

    /// Queries raw JSON row objects for `query`.
    pub async fn query_rows_json(work_dir: &Path, query: &str) -> serde_json::Value {
        use serde_json::{Map, Value, json};
        use sqlx::{Column as _, Row as _, TypeInfo as _, ValueRef as _};
        let pool = back_door(work_dir).await;
        let rows = sqlx::query(sqlx::AssertSqlSafe(query))
            .fetch_all(&pool)
            .await
            .unwrap_or_else(|e| panic!("querying {query}: {e}"));
        pool.close().await;
        let rows: Vec<Value> = rows
            .iter()
            .map(|row| {
                let columns: Map<String, Value> = row
                    .columns()
                    .iter()
                    .map(|column| {
                        let i = column.ordinal();
                        let raw = row.try_get_raw(i).unwrap();
                        let value = if raw.is_null() {
                            Value::Null
                        } else {
                            match raw.type_info().name() {
                                "INTEGER" => json!(row.get::<i64, _>(i)),
                                "REAL" => json!(row.get::<f64, _>(i)),
                                "BLOB" => json!(row.get::<Vec<u8>, _>(i)),
                                _ => json!(row.get::<String, _>(i)),
                            }
                        };
                        (column.name().to_string(), value)
                    })
                    .collect();
                Value::Object(columns)
            })
            .collect();
        Value::Array(rows)
    }

    /// Returns a reference to the underlying `sqlx::SqlitePool`.
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Closes the back-door connection.
    pub async fn close(self) {
        self.pool.close().await;
    }
}
