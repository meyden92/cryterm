use std::time::Duration;

use sqlx::{
    AssertSqlSafe, ConnectOptions, Connection, PgConnection, PgPool, postgres::PgConnectOptions,
};
use tokio::time::{sleep, timeout};

use crate::{postgres_url, random};

/// An empty database, deleted when it is dropped.
pub struct Database {
    postgres: PgConnectOptions,
    name: String,
    /// Not affected by what a test does to the connections of its server.
    pub pool: PgPool,
}

impl Database {
    pub async fn create() -> Self {
        let postgres: PgConnectOptions = postgres_url()
            .parse()
            .expect("CRYTERM_TEST_DATABASE_URL is a Postgres URL");
        let name = format!("cryterm_test_{:032x}", u128::from_ne_bytes(random()));
        run(&postgres, format!("CREATE DATABASE {name}")).await;
        Self {
            pool: PgPool::connect_lazy_with(postgres.clone().database(&name)),
            postgres,
            name,
        }
    }

    pub fn options(&self) -> PgConnectOptions {
        self.postgres.clone().database(&self.name)
    }

    pub fn url(&self) -> String {
        let url = postgres_url();
        let (server, _) = url.rsplit_once('/').expect("a URL with a database");
        format!("{server}/{}", self.name)
    }

    /// Returns the schema with the copies.
    pub async fn copy_tables(&self) -> String {
        let schema = format!("copy_{:032x}", u128::from_ne_bytes(random()));
        let mut copy = format!("CREATE SCHEMA {schema};");
        for table in self.tables().await {
            copy += &format!("CREATE TABLE {schema}.{table} AS TABLE public.{table};");
        }
        self.run(copy).await;
        schema
    }

    pub async fn restore_tables(&self, schema: &str) {
        // Leaves out the checks of the foreign keys, so the order does not matter.
        let mut restore = "SET LOCAL session_replication_role = replica;".to_owned();
        for table in self.tables().await {
            restore += &format!(
                "DELETE FROM public.{table};
                 INSERT INTO public.{table} OVERRIDING SYSTEM VALUE TABLE {schema}.{table};"
            );
        }
        self.run(restore).await;
    }

    async fn tables(&self) -> Vec<String> {
        let tables = "SELECT tablename::text FROM pg_tables WHERE schemaname = 'public'";
        let tables = sqlx::query_scalar(tables).fetch_all(&self.pool).await;
        tables.expect("Postgres answers")
    }

    /// Several statements at once are one transaction.
    async fn run(&self, statements: String) {
        sqlx::raw_sql(AssertSqlSafe(statements))
            .execute(&self.pool)
            .await
            .expect("Postgres runs the statements");
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        let postgres = self.postgres.clone();
        // Also ends the connections that are still open.
        let delete = format!("DROP DATABASE {} WITH (FORCE)", self.name);
        // The runtime of the test cannot be waited for from here.
        let deleting = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a runtime")
                .block_on(run(&postgres, delete));
        });
        // A second panic would hide why the test failed.
        if deleting.join().is_err() && !std::thread::panicking() {
            panic!("the database {} was not deleted", self.name);
        }
    }
}

async fn run(postgres: &PgConnectOptions, statement: String) {
    let mut connection = postgres.connect().await.expect("Postgres is running");
    sqlx::query(AssertSqlSafe(statement))
        .execute(&mut connection)
        .await
        .expect("Postgres runs the statement");
    connection.close().await.expect("Postgres answers");
}

/// Waits until a query of the Sync Server waits for a lock that this connection
/// holds.
pub async fn wait_for_blocked_query(database: &mut PgConnection) {
    let blocked = async {
        while !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (
                 SELECT FROM pg_locks
                 WHERE NOT granted AND pg_backend_pid() = ANY (pg_blocking_pids(pid))
             )",
        )
        .fetch_one(&mut *database)
        .await
        .unwrap()
        {
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(Duration::from_secs(10), blocked)
        .await
        .expect("a query that waits");
}
