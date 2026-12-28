//! Durable routing lives outside the individual agent journals. Never keep a
//! SQLite transaction open while waiting for a team or a provider.
use super::{Binding, Mail};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

#[derive(Clone)]
pub struct Office(Arc<Mutex<Connection>>);

impl Office {
    pub fn open(dir: &Path) -> Result<Self> {
        let path = dir.join("studio.sqlite3");
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(&path)?;
        Self::init(Connection::open(path)?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "
            PRAGMA trusted_schema=OFF;
            PRAGMA synchronous=FULL;
            PRAGMA foreign_keys=ON;
            BEGIN;
            CREATE TABLE IF NOT EXISTS sessions(
                id TEXT PRIMARY KEY, lead TEXT REFERENCES sessions(id),
                workspace TEXT NOT NULL, provider TEXT NOT NULL, model TEXT NOT NULL,
                signature TEXT NOT NULL);
            CREATE INDEX IF NOT EXISTS reports ON sessions(lead);
            CREATE TABLE IF NOT EXISTS mail(
                id TEXT PRIMARY KEY, sender TEXT NOT NULL REFERENCES sessions(id),
                recipient TEXT NOT NULL REFERENCES sessions(id), body TEXT NOT NULL,
                created INTEGER NOT NULL DEFAULT(unixepoch()), origin TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'pending', CHECK(sender<>recipient));
            CREATE INDEX IF NOT EXISTS received ON mail(recipient,status);
            CREATE INDEX IF NOT EXISTS sent ON mail(sender);
            COMMIT;",
        )?;
        if !conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions') WHERE name='tool_mode')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            conn.execute(
                "ALTER TABLE sessions ADD COLUMN tool_mode TEXT NOT NULL DEFAULT 'profile'",
                [],
            )?;
        }
        Ok(Self(Arc::new(Mutex::new(conn))))
    }

    async fn with<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let inner = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let mut db = inner
                .lock()
                .map_err(|_| anyhow::anyhow!("studio database unavailable"))?;
            f(&mut db)
        })
        .await?
    }

    /// Bind before creating the journal. Reopening never silently switches a
    /// saved model or alias to whatever the new process calls "default".
    pub async fn bind(&self, id: &str, recipe: &Binding) -> Result<Binding> {
        let id = id.to_owned();
        let b = recipe.clone();
        self.with(move |db| {
            db.execute(
                "INSERT INTO sessions(id,workspace,provider,model,signature,tool_mode) VALUES (?,?,?,?,?,?)
                ON CONFLICT(id) DO NOTHING",
                params![id, b.workspace, b.provider, b.model, b.signature,b.tool_mode],
            )?;
            Ok(db.query_row(
                "SELECT workspace,provider,model,signature,tool_mode FROM sessions WHERE id=?",
                [id],
                |r| {
                    Ok(Binding {
                        workspace: r.get(0)?,
                        provider: r.get(1)?,
                        model: r.get(2)?,
                        signature: r.get(3)?,
                        tool_mode:r.get(4)?,
                    })
                },
            )?)
        })
        .await
    }

    pub async fn annotate(
        &self,
        mut rows: Vec<crate::sessions::Summary>,
    ) -> Result<Vec<crate::sessions::Summary>> {
        self.with(move |db| {
            let mut stmt = db.prepare_cached(
                "SELECT lead,
                (SELECT count(*) FROM mail WHERE recipient=?1 AND status='pending')
                FROM sessions WHERE id=?1",
            )?;
            for row in &mut rows {
                (row.lead, row.pending) =
                    stmt.query_row([&row.id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            }
            Ok(rows)
        })
        .await
    }

    /// Cycle detection and reassignment form one statement, including when
    /// two browser tabs try to make each other the lead at the same time.
    pub async fn assign(&self, id: String, lead: Option<String>) -> Result<bool> {
        self.with(move |db| {
            Ok(db.execute(
                "WITH RECURSIVE ancestors(id) AS (
                SELECT ?2 UNION SELECT s.lead FROM sessions s JOIN ancestors a ON s.id=a.id
            ) UPDATE sessions SET lead=?2 WHERE id=?1 AND NOT EXISTS (
                SELECT 1 FROM ancestors WHERE id=?1)",
                params![id, lead],
            )? == 1)
        })
        .await
    }

    pub async fn contacts(&self, id: String) -> Result<Vec<(String, String)>> {
        self.with(move |db| {
            let mut stmt = db.prepare(
                "SELECT id, CASE WHEN lead=?1 THEN 'report' ELSE 'lead' END
              FROM sessions WHERE lead=?1 OR id=(SELECT lead FROM sessions WHERE id=?1) ORDER BY id"
            )?;
            Ok(stmt
                .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    pub async fn enqueue(
        &self,
        from: String,
        to: String,
        text: String,
        agent: bool,
    ) -> Result<Option<String>> {
        let id = crate::random_hex::<16>()?;
        self.with(move |db| {
            // Re-check the edge at insertion, even if a previous contacts call
            // returned it. An operator may have detached either session.
            let added = db.execute(
                "INSERT INTO mail(id,sender,recipient,body,origin)
                SELECT ?1,?2,?3,?4,?5 WHERE ?2<>?3
                AND (SELECT count(*) FROM mail WHERE recipient=?3 AND status='pending')<64
                AND (?5='user' OR EXISTS(SELECT 1 FROM sessions
                    WHERE (id=?2 AND lead=?3) OR (id=?3 AND lead=?2)))",
                params![id, from, to, text, if agent { "agent" } else { "user" }],
            )?;
            Ok((added == 1).then_some(id))
        })
        .await
    }

    pub async fn messages(&self, id: String) -> Result<Vec<Mail>> {
        self.with(move |db| {
            // Pending messages cannot be pushed off screen by sent history.
            let mut stmt = db.prepare(
                "SELECT id,sender,recipient,body,created,origin,status FROM mail
                WHERE sender=?1 OR recipient=?1 ORDER BY
                (recipient=?1 AND status='pending') DESC,rowid DESC LIMIT 128",
            )?;
            Ok(stmt
                .query_map([id], |r| {
                    Ok(Mail {
                        id: r.get(0)?,
                        from: r.get(1)?,
                        to: r.get(2)?,
                        text: r.get(3)?,
                        created: r.get(4)?,
                        origin: r.get(5)?,
                        status: r.get(6)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await
    }

    // Persist the uncertain state BEFORE crossing the scheduler boundary.
    // A crash between two independent SQLite commits must never cause an
    // automatic duplicate. Only this request can claim a pending message.
    pub async fn claim(
        &self,
        recipient: String,
        id: String,
        dismiss: bool,
    ) -> Result<Option<(String, String, String)>> {
        self.with(move |db| {
            Ok(db
                .query_row(
                    "UPDATE mail SET status=?3 WHERE id=?1 AND recipient=?2 AND status='pending'
             RETURNING sender,origin,body",
                    params![
                        id,
                        recipient,
                        if dismiss { "dismissed" } else { "uncertain" }
                    ],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?)
        })
        .await
    }

    pub async fn settle(&self, id: String, delivered: bool) -> Result<()> {
        self.with(move |db| {
            ensure!(
                db.execute(
                    "UPDATE mail SET status=? WHERE id=? AND status='uncertain'",
                    params![if delivered { "delivered" } else { "pending" }, id]
                )? == 1,
                "mail claim lost"
            );
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn fixture() -> Result<Office> {
        let office = Office::init(Connection::open_in_memory()?)?;
        let binding = Binding {
            workspace: "default".into(),
            provider: "default".into(),
            model: "test".into(),
            signature: "test".into(),
            tool_mode: "profile".into(),
        };
        for id in ["lead", "qa", "dev", "worker"] {
            office.bind(id, &binding).await?;
        }
        for (id, lead) in [("dev", "lead"), ("qa", "lead"), ("worker", "qa")] {
            assert!(office.assign(id.into(), Some(lead.into())).await?);
        }
        Ok(office)
    }

    #[tokio::test]
    async fn agent_mail_rechecks_direct_relationship_at_send_time() -> Result<()> {
        let office = fixture().await?;
        let send =
            |from: &str, to: &str| office.enqueue(from.into(), to.into(), "hello".into(), true);
        assert!(send("qa", "lead").await?.is_some());
        assert!(send("lead", "qa").await?.is_some());
        assert!(send("qa", "dev").await?.is_none());
        assert!(send("worker", "lead").await?.is_none());
        assert!(!office.assign("lead".into(), Some("worker".into())).await?);
        assert_eq!(office.contacts("worker".into()).await?.len(), 1);
        assert!(office.assign("worker".into(), None).await?);
        assert!(send("worker", "qa").await?.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn lost_delivery_receipt_never_reopens_the_envelope() -> Result<()> {
        let office = fixture().await?;
        let id = office
            .enqueue("dev".into(), "qa".into(), "request".into(), false)
            .await?
            .unwrap();
        assert!(
            office
                .claim("dev".into(), id.clone(), false)
                .await?
                .is_none()
        );
        assert!(
            office
                .claim("qa".into(), id.clone(), false)
                .await?
                .is_some()
        );
        assert!(
            office
                .claim("qa".into(), id.clone(), false)
                .await?
                .is_none()
        );
        assert_eq!(office.messages("qa".into()).await?[0].status, "uncertain");
        office.settle(id.clone(), true).await?;
        assert!(office.settle(id, false).await.is_err());
        Ok(())
    }
}
