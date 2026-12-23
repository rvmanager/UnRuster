//! `pool-in-transaction`: every line that must be a row ends in `// GIVEN` or
//! `// HELPER`; every other line must be silent.

use sqlx::{PgConnection, PgPool, Postgres, Transaction};

pub type Database = PgPool;

pub struct Digests {
    pool: PgPool,
    identity: PgPool,
    audit: Audit,
}

pub struct Audit {
    db: Database,
}

impl Digests {
    /// FIELD_REPORTS 2026-12-22 #122, `Digests::run` as it was.
    pub async fn run(&self) -> Result<(), Error> {
        let mut tx = self.pool.begin().await?;
        let through = newest_change(&self.pool).await?; // GIVEN
        let read = Read::gather(&self.pool, through).await?; // GIVEN
        store(&mut tx, &read).await?;
        tx.commit().await?;
        // The connection is back: this may take it.
        newest_change(&self.pool).await?;
        Ok(())
    }

    /// `ListServiceImpl::resolve`: a query run on the pool itself, through a
    /// clone and a wrapped future.
    pub async fn resolve(&self) -> Result<(), Error> {
        let pool = self.pool.clone();
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(Error::from)?;
        sqlx::query("SELECT 1").execute(&pool).await?; // GIVEN
        timeout(SECOND, newest_change(&pool)).await?; // GIVEN
        let (_a, _b) = tokio::join!(store(&mut tx, &NOTHING), newest_change(&pool)); // GIVEN
        self.pool.acquire().await?; // GIVEN
        tx.rollback().await?;
        self.pool.acquire().await?;
        Ok(())
    }

    /// `ConsoleServiceImpl::withdraw`: dropped in the branch that leaves.
    pub async fn withdraw(&self, id: i64) -> Result<Signal, Error> {
        let mut tx = self.pool.begin().await?;
        let Some(row) = lock(&mut tx, id).await? else {
            drop(tx);
            return shared_signal(&self.pool, id).await;
        };
        if row.done {
            tx.commit().await?;
            return shared_signal(&self.pool, id).await;
        }
        if row.odd {
            shared_signal(&self.pool, id).await?; // GIVEN
        }
        tx.commit().await?;
        shared_signal(&self.pool, id).await
    }

    /// Gone out of scope, moved away, another pool, another task.
    pub async fn elsewhere(&self) -> Result<(), Error> {
        {
            let mut conn = self.pool.acquire().await?;
            store(&mut conn, &NOTHING).await?;
        }
        newest_change(&self.pool).await?;
        let mut tx = self.pool.begin().await?;
        newest_change(&self.identity).await?;
        let pool = self.pool.clone();
        tokio::spawn(async move { newest_change(&pool).await });
        store(&mut tx, &NOTHING).await?;
        finish(tx).await?;
        newest_change(&self.pool).await?;
        Ok(())
    }

    /// A helper that takes its own connection, one and two calls away, and
    /// through a field of a field whose type is an alias of the pool's.
    pub async fn helped(&self) -> Result<(), Error> {
        let mut tx = self.pool.begin().await?;
        self.count().await?; // HELPER
        self.count_twice().await?; // HELPER
        self.on(&mut tx).await?;
        self.count_later();
        self.audit.write().await?;
        tx.commit().await?;
        let mut tx = self.audit.db.begin().await?;
        self.audit.write().await?; // HELPER
        self.count().await?;
        tx.commit().await?;
        Ok(())
    }

    async fn count(&self) -> Result<i64, Error> {
        sqlx::query_scalar("SELECT 1").fetch_one(&self.pool).await
    }

    async fn count_twice(&self) -> Result<i64, Error> {
        Ok(self.count().await? + self.count().await?)
    }

    async fn on(&self, conn: &mut PgConnection) -> Result<(), Error> {
        store(conn, &NOTHING).await
    }

    fn count_later(&self) {
        let pool = self.pool.clone();
        tokio::spawn(async move { newest_change(&pool).await });
    }

    /// A transaction a fn of the tree opens.
    pub async fn scoped(&self) -> Result<(), Error> {
        let mut tx = begin_scoped(&self.pool, 7).await?;
        newest_change(&self.pool).await?; // GIVEN
        tx.commit().await?;
        Ok(())
    }
}

impl Audit {
    async fn write(&self) -> Result<(), Error> {
        sqlx::query("INSERT").execute(&self.db).await?;
        Ok(())
    }
}

async fn begin_scoped(pool: &PgPool, id: i64) -> Result<Transaction<'static, Postgres>, Error> {
    let mut tx = pool.begin().await?;
    lock(&mut tx, id).await?;
    Ok(tx)
}

/// A pooled connection counts as much as a transaction, in a loop too, and
/// one taken again each round is back in between.
pub async fn sweep(db: &PgPool, ids: &[i64]) -> Result<(), Error> {
    for id in ids {
        let mut conn = db.acquire().await?;
        lock(&mut conn, *id).await?;
        if *id == 0 {
            break;
        }
    }
    let mut conn = db.acquire().await?;
    for id in ids {
        shared_signal(db, *id).await?; // GIVEN
        lock(&mut conn, *id).await?;
    }
    Ok(())
}

/// Held on one arm only, and never waited for.
pub async fn arms(pool: &PgPool, id: i64) -> Result<(), Error> {
    match pool.try_begin().await? {
        Some(mut tx) => {
            lock(&mut tx, id).await?;
            newest_change(pool).await?; // GIVEN
            tx.commit().await?;
        }
        None => {
            newest_change(pool).await?;
        }
    }
    newest_change(pool).await?;
    Ok(())
}

/// Called `pool` and no connection pool at all.
pub async fn threads(pool: &ThreadPool, db: &PgPool) -> Result<(), Error> {
    let mut tx = db.begin().await?;
    pool.run(7).await?;
    lock(&mut tx, 7).await?;
    let worker = pool.begin().await?;
    pool.run(worker).await?;
    tx.commit().await?;
    Ok(())
}
