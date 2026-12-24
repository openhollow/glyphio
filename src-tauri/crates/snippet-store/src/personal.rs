//! Bookkeeping for encrypted sync of the user's own snippets between their devices.
//!
//! Off unless [`SnippetStore::bind_personal`] was called: without a binding nothing here returns
//! a record. A binding names one server, one identity and one key, so personal records never
//! follow a changed connection to a different server or account.
//!
//! `personal_pushed` holds a row for each record the server has. A row's version is the one both
//! sides agree on, or 0 when the server is known to hold something older than the local copy.

use rusqlite::{Connection, OptionalExtension};

use crate::{
    has_exec_vars, prefixed_columns, row_to_group, row_to_snippet, vars_to_text, ChangeEntity,
    ChangeKind, ChangeOrigin, Group, Result, Snippet, SnippetStore, COLUMNS, GROUP_COLUMNS,
};

/// What personal sync is tied to on this device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonalBinding {
    pub backend: String,
    pub sub: String,
    pub key_id: String,
}

/// A local change the personal store on the server doesn't have yet.
#[derive(Debug, Clone)]
pub enum PersonalChange {
    Snippet(Snippet),
    Group(Group),
    /// The record stopped being personal (it was shared with a team, or became executable), so
    /// the copy on the server should be blanked. Other devices keep what they have.
    Moved { id: String, updated_at: String, version: i64 },
}

/// How a pulled record compared with the local one.
enum Compared {
    New,
    Newer,
    Same,
    Older,
}

fn compare(conn: &Connection, table: &str, id: &str, at: &str, version: i64) -> Result<Compared> {
    let local: Option<(String, i64)> = conn
        .query_row(&format!("SELECT updated_at, version FROM {table} WHERE id=?1"), [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    Ok(match local {
        None => Compared::New,
        Some((u, v)) => match (at, version).cmp(&(u.as_str(), v)) {
            std::cmp::Ordering::Greater => Compared::Newer,
            std::cmp::Ordering::Equal => Compared::Same,
            std::cmp::Ordering::Less => Compared::Older,
        },
    })
}

fn mark(conn: &Connection, id: &str, version: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO personal_pushed (id, version) VALUES (?1,?2)
         ON CONFLICT(id) DO UPDATE SET version = excluded.version",
        rusqlite::params![id, version],
    )?;
    Ok(())
}

/// Command snippets and executable variables stay on the device that has them, as for teams.
fn syncable(s: &Snippet) -> bool {
    s.team.is_none() && s.kind != "command" && !has_exec_vars(&s.variables)
}

impl SnippetStore {
    pub fn personal_binding(&self) -> Result<Option<PersonalBinding>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row("SELECT backend, sub, key_id FROM personal_sync", [], |r| {
                Ok(PersonalBinding { backend: r.get(0)?, sub: r.get(1)?, key_id: r.get(2)? })
            })
            .optional()?)
    }

    /// Turn personal sync on for this device, starting from a full pull.
    pub fn bind_personal(&self, b: &PersonalBinding) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM personal_pushed", [])?;
        tx.execute(
            "INSERT OR REPLACE INTO personal_sync (one, backend, sub, key_id, cursor)
             VALUES (1,?1,?2,?3,0)",
            rusqlite::params![b.backend, b.sub, b.key_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Turn personal sync off for this device. Snippets stay.
    pub fn unbind_personal(&self) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM personal_sync", [])?;
        tx.execute("DELETE FROM personal_pushed", [])?;
        tx.commit()?;
        Ok(())
    }

    pub fn personal_cursor(&self) -> Result<u64> {
        let conn = self.conn.lock().unwrap();
        let v: Option<i64> =
            conn.query_row("SELECT cursor FROM personal_sync", [], |r| r.get(0)).optional()?;
        Ok(v.unwrap_or(0) as u64)
    }

    pub fn set_personal_cursor(&self, cursor: u64) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("UPDATE personal_sync SET cursor=?1", [cursor as i64])?;
        Ok(())
    }

    /// Record that the server holds this record at `version`.
    pub fn mark_personal_pushed(&self, id: &str, version: i64) -> Result<()> {
        mark(&self.conn.lock().unwrap(), id, version)
    }

    /// Everything the server lacks, groups first. Empty when personal sync is off.
    pub fn dirty_personal(&self) -> Result<Vec<PersonalChange>> {
        if self.personal_binding()?.is_none() {
            return Ok(Vec::new());
        }
        let conn = self.conn.lock().unwrap();
        // A record that was deleted before the server ever saw it has nothing to tell.
        const DIRTY: &str = "r.version > COALESCE(p.version, 0)
             AND (p.id IS NOT NULL OR (r.team IS NULL AND r.deleted_at IS NULL))";
        let mut out = Vec::new();

        let cols = prefixed_columns("r", GROUP_COLUMNS);
        let mut stmt = conn.prepare(&format!(
            "SELECT {cols} FROM groups r LEFT JOIN personal_pushed p ON p.id = r.id
             WHERE {DIRTY} ORDER BY r.updated_at"
        ))?;
        for g in stmt.query_map([], row_to_group)? {
            let g = g?;
            out.push(if g.team.is_none() {
                PersonalChange::Group(g)
            } else {
                PersonalChange::Moved { id: g.id, updated_at: g.updated_at, version: g.version }
            });
        }

        let cols = prefixed_columns("r", COLUMNS);
        let mut stmt = conn.prepare(&format!(
            "SELECT {cols}, p.id IS NOT NULL FROM snippets r
             LEFT JOIN personal_pushed p ON p.id = r.id
             WHERE {DIRTY} ORDER BY r.updated_at"
        ))?;
        for row in stmt.query_map([], |r| Ok((row_to_snippet(r)?, r.get::<_, bool>(14)?)))? {
            let (s, on_server) = row?;
            if syncable(&s) {
                out.push(PersonalChange::Snippet(s));
            } else if on_server {
                out.push(PersonalChange::Moved {
                    id: s.id,
                    updated_at: s.updated_at,
                    version: s.version,
                });
            }
        }
        Ok(out)
    }

    /// Apply a snippet pulled from the personal store, last write winning. A local snippet that
    /// was never synced and says exactly the same is dropped in its favour: that is what two
    /// devices filled from the same export look like.
    pub fn apply_personal_snippet(&self, s: &Snippet) -> Result<bool> {
        let kind = {
            let mut conn = self.conn.lock().unwrap();
            let tx = conn.transaction()?;
            let found = compare(&tx, "snippets", &s.id, &s.updated_at, s.version)?;
            let kind = match found {
                Compared::Same | Compared::Older => {
                    let agreed = if matches!(found, Compared::Same) { s.version } else { 0 };
                    mark(&tx, &s.id, agreed)?;
                    tx.commit()?;
                    return Ok(false);
                }
                Compared::New if s.deleted_at.is_some() => ChangeKind::Deleted,
                Compared::New => ChangeKind::Created,
                Compared::Newer if s.deleted_at.is_some() => ChangeKind::Deleted,
                Compared::Newer => ChangeKind::Updated,
            };
            let vars = vars_to_text(&s.variables)?;
            if matches!(kind, ChangeKind::Created) {
                tx.execute(
                    "DELETE FROM snippets WHERE id = (
                        SELECT id FROM snippets
                        WHERE team IS NULL AND deleted_at IS NULL AND trigger=?1
                          AND replacement=?2 AND variables IS ?3 AND app_scope IS ?4
                          AND format=?5 AND kind=?6 AND enabled=?7
                          AND id NOT IN (SELECT id FROM personal_pushed)
                        LIMIT 1)",
                    rusqlite::params![
                        s.trigger, s.replacement, vars, s.app_scope, s.format, s.kind, s.enabled
                    ],
                )?;
            }
            tx.execute(
                "INSERT INTO snippets (id, trigger, replacement, variables, app_scope, owner,
                    team, updated_at, version, deleted_at, format, group_id, kind, enabled)
                 VALUES (?1,?2,?3,?4,?5,?6,NULL,?7,?8,?9,?10,?11,?12,?13)
                 ON CONFLICT(id) DO UPDATE SET trigger=?2, replacement=?3, variables=?4,
                    app_scope=?5, owner=?6, team=NULL, updated_at=?7, version=?8, deleted_at=?9,
                    format=?10, group_id=?11, kind=?12, enabled=?13",
                rusqlite::params![
                    s.id, s.trigger, s.replacement, vars, s.app_scope, s.owner, s.updated_at,
                    s.version, s.deleted_at, s.format, s.group_id, s.kind, s.enabled,
                ],
            )?;
            mark(&tx, &s.id, s.version)?;
            tx.commit()?;
            kind
        };
        self.notify(kind, ChangeEntity::Snippet, ChangeOrigin::Remote, &s.id);
        Ok(true)
    }

    /// Apply a group pulled from the personal store. A local group of the same name that was
    /// never synced is merged into it.
    pub fn apply_personal_group(&self, g: &Group) -> Result<bool> {
        let kind = {
            let mut conn = self.conn.lock().unwrap();
            let tx = conn.transaction()?;
            let found = compare(&tx, "groups", &g.id, &g.updated_at, g.version)?;
            let kind = match found {
                Compared::Same | Compared::Older => {
                    let agreed = if matches!(found, Compared::Same) { g.version } else { 0 };
                    mark(&tx, &g.id, agreed)?;
                    tx.commit()?;
                    return Ok(false);
                }
                Compared::New if g.deleted_at.is_some() => ChangeKind::Deleted,
                Compared::New => ChangeKind::Created,
                Compared::Newer if g.deleted_at.is_some() => ChangeKind::Deleted,
                Compared::Newer => ChangeKind::Updated,
            };
            if matches!(kind, ChangeKind::Created) {
                let twin: Option<String> = tx
                    .query_row(
                        "SELECT id FROM groups WHERE name=?1 AND team IS NULL
                           AND deleted_at IS NULL AND id NOT IN (SELECT id FROM personal_pushed)
                         LIMIT 1",
                        [&g.name],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(twin) = twin {
                    tx.execute(
                        "UPDATE snippets SET group_id=?2 WHERE group_id=?1",
                        [&twin, &g.id],
                    )?;
                    tx.execute("DELETE FROM groups WHERE id=?1", [&twin])?;
                }
            }
            tx.execute(
                "INSERT INTO groups (id, name, sort_order, team, updated_at, version, deleted_at)
                 VALUES (?1,?2,?3,NULL,?4,?5,?6)
                 ON CONFLICT(id) DO UPDATE SET name=?2, sort_order=?3, team=NULL, updated_at=?4,
                    version=?5, deleted_at=?6",
                rusqlite::params![
                    g.id, g.name, g.sort_order, g.updated_at, g.version, g.deleted_at
                ],
            )?;
            if g.deleted_at.is_some() {
                tx.execute("UPDATE snippets SET group_id=NULL WHERE group_id=?1", [&g.id])?;
            }
            mark(&tx, &g.id, g.version)?;
            tx.commit()?;
            kind
        };
        self.notify(kind, ChangeEntity::Group, ChangeOrigin::Remote, &g.id);
        Ok(true)
    }
}
