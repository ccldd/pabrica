//! Todos, reminders, links, history and notifications. Owned by stream S1.

use pabrica_core::{
    EntityRef, HistoryEntry, HistoryFilter, HistoryId, Notification, NotificationId, PrSnapshot,
    REVISIT_WINDOW_SECS, RecentItem, Reminder, ReminderId, SearchKind, Timestamp, Todo, TodoFilter,
    TodoId, TodoView,
};
use rusqlite::{Connection, OptionalExtension, params_from_iter, types::Value};

use crate::search::{Doc, index, unindex};
use crate::sqlite::{ms, query_all, query_one, tag, to_json};
use crate::{Store, StoreError};

impl Store {
    // ---- Todos and reminders ----

    /// Saves the todo, mirrors its links into the links table and reindexes it.
    pub fn upsert_todo(&self, t: &Todo) -> Result<(), StoreError> {
        self.write(|tx| {
            tx.execute(
                "INSERT INTO todos(id, done_at, due_at, ord, created_at, data)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(id) DO UPDATE SET done_at = excluded.done_at, due_at = excluded.due_at,
                   ord = excluded.ord, created_at = excluded.created_at, data = excluded.data",
                (
                    t.id.as_str(),
                    t.done_at.map(ms),
                    t.due_at.map(ms),
                    t.order,
                    ms(t.created_at),
                    to_json(t)?,
                ),
            )?;
            let src = EntityRef::Todo(t.id.clone());
            tx.execute("DELETE FROM links WHERE src_key = ?1", [t.id.as_str()])?;
            for dst in &t.links {
                insert_link(tx, &src, dst, t.updated_at)?;
            }
            index(
                tx,
                &Doc {
                    kind: SearchKind::Todo,
                    key: t.id.as_str(),
                    target: src.clone(),
                    title: &t.title,
                    body: &t.body_md,
                    open: !t.is_done(),
                },
            )
        })
    }

    pub fn todo(&self, id: &TodoId) -> Result<Option<Todo>, StoreError> {
        self.read(|c| query_one(c, "SELECT data FROM todos WHERE id = ?1", [id.as_str()]))
    }

    /// Todos with their reminders: open first in list order, then done ones, newest first.
    pub fn todos(&self, f: &TodoFilter) -> Result<Vec<TodoView>, StoreError> {
        let mut sql = String::from("SELECT data FROM todos WHERE 1 = 1");
        let mut params: Vec<Value> = Vec::new();
        if !f.include_done {
            sql.push_str(" AND done_at IS NULL");
        }
        if let Some(target) = &f.linked_to {
            sql.push_str(" AND id IN (SELECT src_key FROM links WHERE dst_key = ?)");
            params.push(target.key().into());
        }
        sql.push_str(" ORDER BY done_at IS NOT NULL, done_at DESC, ord, created_at");
        let text = f.text.as_deref().map(str::to_lowercase);
        self.read(|c| {
            let todos: Vec<Todo> = query_all(c, &sql, params_from_iter(params))?;
            todos
                .into_iter()
                .filter(|t| {
                    text.as_deref().is_none_or(|q| {
                        t.title.to_lowercase().contains(q) || t.body_md.to_lowercase().contains(q)
                    })
                })
                .map(|todo| {
                    let reminders = reminders_for(c, &todo.id)?;
                    Ok(TodoView { todo, reminders })
                })
                .collect()
        })
    }

    /// Deletes the todo, its reminders and its links.
    pub fn delete_todo(&self, id: &TodoId) -> Result<bool, StoreError> {
        self.write(|tx| {
            unindex(tx, SearchKind::Todo, id.as_str())?;
            tx.execute("DELETE FROM links WHERE src_key = ?1", [id.as_str()])?;
            Ok(tx.execute("DELETE FROM todos WHERE id = ?1", [id.as_str()])? == 1)
        })
    }

    /// Fails if the reminder's todo does not exist.
    pub fn upsert_reminder(&self, r: &Reminder) -> Result<(), StoreError> {
        self.write(|tx| {
            tx.execute(
                "INSERT INTO reminders(id, todo_id, fired_at, data) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(id) DO UPDATE SET todo_id = excluded.todo_id,
                   fired_at = excluded.fired_at, data = excluded.data",
                (
                    r.id.as_str(),
                    r.todo_id.as_str(),
                    r.fired_at.map(ms),
                    to_json(r)?,
                ),
            )?;
            Ok(())
        })
    }

    pub fn reminder(&self, id: &ReminderId) -> Result<Option<Reminder>, StoreError> {
        self.read(|c| query_one(c, "SELECT data FROM reminders WHERE id = ?1", [id.as_str()]))
    }

    pub fn reminders_for_todo(&self, todo: &TodoId) -> Result<Vec<Reminder>, StoreError> {
        self.read(|c| reminders_for(c, todo))
    }

    /// Reminders not yet fired, with the todos they belong to, for `core::due_reminders`.
    pub fn pending_reminders(&self) -> Result<(Vec<Todo>, Vec<Reminder>), StoreError> {
        self.read(|c| {
            Ok((
                query_all(
                    c,
                    "SELECT data FROM todos WHERE id IN
                       (SELECT todo_id FROM reminders WHERE fired_at IS NULL)",
                    [],
                )?,
                query_all(
                    c,
                    "SELECT data FROM reminders WHERE fired_at IS NULL ORDER BY id",
                    [],
                )?,
            ))
        })
    }

    pub fn delete_reminder(&self, id: &ReminderId) -> Result<bool, StoreError> {
        self.write(|tx| Ok(tx.execute("DELETE FROM reminders WHERE id = ?1", [id.as_str()])? == 1))
    }

    // ---- Links ----

    /// Links any two entities, e.g. a row to a work item it came from. Idempotent.
    pub fn add_link(
        &self,
        src: &EntityRef,
        dst: &EntityRef,
        at: Timestamp,
    ) -> Result<(), StoreError> {
        self.write(|tx| insert_link(tx, src, dst, at))
    }

    pub fn remove_link(&self, src: &EntityRef, dst: &EntityRef) -> Result<bool, StoreError> {
        self.write(|tx| {
            Ok(tx.execute(
                "DELETE FROM links WHERE src_key = ?1 AND dst_key = ?2",
                (src.key(), dst.key()),
            )? == 1)
        })
    }

    /// What `src` links to, oldest link first.
    pub fn links_from(&self, src: &EntityRef) -> Result<Vec<EntityRef>, StoreError> {
        self.read(|c| {
            query_all(
                c,
                "SELECT dst FROM links WHERE src_key = ?1 ORDER BY created_at",
                [src.key()],
            )
        })
    }

    /// What links to `dst`, oldest link first.
    pub fn links_to(&self, dst: &EntityRef) -> Result<Vec<EntityRef>, StoreError> {
        self.read(|c| {
            query_all(
                c,
                "SELECT src FROM links WHERE dst_key = ?1 ORDER BY created_at",
                [dst.key()],
            )
        })
    }

    // ---- History ----

    /// Records a visit. A repeat visit within 60 seconds updates the last entry instead.
    pub fn record_visit(
        &self,
        target: &EntityRef,
        title: &str,
        subtitle: Option<&str>,
        at: Timestamp,
    ) -> Result<HistoryEntry, StoreError> {
        let key = target.key();
        self.write(|tx| {
            let recent: Option<String> = tx
                .query_row(
                    "SELECT id FROM history WHERE target_key = ?1 AND visited_at >= ?2
                     ORDER BY visited_at DESC LIMIT 1",
                    (&key, ms(at) - REVISIT_WINDOW_SECS * 1000),
                    |r| r.get(0),
                )
                .optional()?;
            let id = match recent {
                Some(id) => {
                    tx.execute(
                        "UPDATE history SET title = ?2, subtitle = ?3, visited_at = ?4 WHERE id = ?1",
                        (&id, title, subtitle, ms(at)),
                    )?;
                    HistoryId(id)
                }
                None => {
                    let id = HistoryId::new();
                    tx.execute(
                        "INSERT INTO history(id, target_key, target_kind, target, title, subtitle, visited_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        (
                            id.as_str(),
                            &key,
                            tag(&target.kind())?,
                            to_json(target)?,
                            title,
                            subtitle,
                            ms(at),
                        ),
                    )?;
                    id
                }
            };
            Ok(HistoryEntry {
                id,
                target: target.clone(),
                title: title.to_owned(),
                subtitle: subtitle.map(str::to_owned),
                visited_at: at,
            })
        })
    }

    /// Every visit, newest first. Page backwards with `filter.before`.
    pub fn history(&self, f: &HistoryFilter) -> Result<Vec<HistoryEntry>, StoreError> {
        let mut sql =
            String::from("SELECT id, target, title, subtitle, visited_at FROM history WHERE 1 = 1");
        let mut params: Vec<Value> = Vec::new();
        if !f.kinds.is_empty() {
            sql.push_str(&format!(
                " AND target_kind IN ({})",
                vec!["?"; f.kinds.len()].join(", ")
            ));
            for k in &f.kinds {
                params.push(tag(k)?.into());
            }
        }
        if let Some(before) = f.before {
            sql.push_str(" AND visited_at < ?");
            params.push(ms(before).into());
        }
        if let Some(text) = f.text.as_deref().filter(|t| !t.is_empty()) {
            sql.push_str(
                " AND (title LIKE ? ESCAPE '\\' OR IFNULL(subtitle, '') LIKE ? ESCAPE '\\')",
            );
            let pattern = format!("%{}%", escape_like(text));
            params.push(pattern.clone().into());
            params.push(pattern.into());
        }
        sql.push_str(" ORDER BY visited_at DESC, id DESC LIMIT ?");
        params.push(i64::from(f.limit).into());
        self.read(|c| {
            let mut st = c.prepare_cached(&sql)?;
            let rows = st.query_map(params_from_iter(params), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?;
            rows.map(|row| {
                let (id, target, title, subtitle, visited) = row?;
                Ok(HistoryEntry {
                    id: HistoryId(id),
                    target: serde_json::from_str(&target)?,
                    title,
                    subtitle,
                    visited_at: from_ms(visited)?,
                })
            })
            .collect()
        })
    }

    /// The sidebar list: every pinned item first, then up to `limit` other distinct targets,
    /// newest first.
    pub fn recent(&self, limit: u32) -> Result<Vec<RecentItem>, StoreError> {
        self.read(|c| {
            let mut items = Vec::new();
            let mut st = c.prepare_cached(
                "SELECT p.target, p.title, IFNULL(MAX(h.visited_at), p.pinned_at)
                 FROM pins p LEFT JOIN history h ON h.target_key = p.target_key
                 GROUP BY p.target_key ORDER BY p.pinned_at DESC",
            )?;
            for row in st.query_map([], recent_row)? {
                items.push(recent_item(c, row?, true)?);
            }
            // SQLite takes the bare columns from the row holding MAX(visited_at).
            let mut st = c.prepare_cached(
                "SELECT target, title, MAX(visited_at) FROM history
                 WHERE target_key NOT IN (SELECT target_key FROM pins)
                 GROUP BY target_key ORDER BY MAX(visited_at) DESC LIMIT ?1",
            )?;
            for row in st.query_map([i64::from(limit)], recent_row)? {
                items.push(recent_item(c, row?, false)?);
            }
            Ok(items)
        })
    }

    /// Pins or unpins a target. Pinning keeps the title of its latest visit.
    pub fn set_pinned(
        &self,
        target: &EntityRef,
        pinned: bool,
        at: Timestamp,
    ) -> Result<(), StoreError> {
        let key = target.key();
        self.write(|tx| {
            if !pinned {
                tx.execute("DELETE FROM pins WHERE target_key = ?1", [&key])?;
                return Ok(());
            }
            let title: Option<String> = tx
                .query_row(
                    "SELECT title FROM history WHERE target_key = ?1
                     ORDER BY visited_at DESC LIMIT 1",
                    [&key],
                    |r| r.get(0),
                )
                .optional()?;
            tx.execute(
                "INSERT INTO pins(target_key, target, title, pinned_at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(target_key) DO NOTHING",
                (
                    &key,
                    to_json(target)?,
                    title.unwrap_or_else(|| key.clone()),
                    ms(at),
                ),
            )?;
            Ok(())
        })
    }

    /// Deletes history, or only entries older than `before`. Pinned targets are kept.
    pub fn clear_history(&self, before: Option<Timestamp>) -> Result<usize, StoreError> {
        self.write(|tx| {
            Ok(tx.execute(
                "DELETE FROM history WHERE (?1 IS NULL OR visited_at < ?1)
                 AND target_key NOT IN (SELECT target_key FROM pins)",
                [before.map(ms)],
            )?)
        })
    }

    // ---- Notifications ----

    /// Adds a notification. False, and nothing stored, if its dedupe key is already there.
    pub fn add_notification(&self, n: &Notification) -> Result<bool, StoreError> {
        self.write(|tx| {
            Ok(tx.execute(
                "INSERT INTO notifications(id, dedupe_key, created_at, read_at, resolved_at, data)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT DO NOTHING",
                notification_params(n)?,
            )? == 1)
        })
    }

    /// Saves changes to a notification, such as `read_at` or `resolved_at`.
    pub fn upsert_notification(&self, n: &Notification) -> Result<(), StoreError> {
        self.write(|tx| {
            tx.execute(
                "INSERT INTO notifications(id, dedupe_key, created_at, read_at, resolved_at, data)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(id) DO UPDATE SET dedupe_key = excluded.dedupe_key,
                   created_at = excluded.created_at, read_at = excluded.read_at,
                   resolved_at = excluded.resolved_at, data = excluded.data",
                notification_params(n)?,
            )?;
            Ok(())
        })
    }

    pub fn notification(&self, id: &NotificationId) -> Result<Option<Notification>, StoreError> {
        self.read(|c| {
            query_one(
                c,
                "SELECT data FROM notifications WHERE id = ?1",
                [id.as_str()],
            )
        })
    }

    pub fn notification_by_key(
        &self,
        dedupe_key: &str,
    ) -> Result<Option<Notification>, StoreError> {
        self.read(|c| {
            query_one(
                c,
                "SELECT data FROM notifications WHERE dedupe_key = ?1",
                [dedupe_key],
            )
        })
    }

    /// The feed, newest first.
    pub fn notifications(
        &self,
        include_resolved: bool,
        limit: u32,
    ) -> Result<Vec<Notification>, StoreError> {
        self.read(|c| {
            query_all(
                c,
                "SELECT data FROM notifications WHERE (?1 OR resolved_at IS NULL)
                 ORDER BY created_at DESC, id DESC LIMIT ?2",
                (include_resolved, i64::from(limit)),
            )
        })
    }

    pub fn delete_notification(&self, id: &NotificationId) -> Result<bool, StoreError> {
        self.write(|tx| {
            Ok(tx.execute("DELETE FROM notifications WHERE id = ?1", [id.as_str()])? == 1)
        })
    }
}

fn insert_link(
    c: &Connection,
    src: &EntityRef,
    dst: &EntityRef,
    at: Timestamp,
) -> Result<(), StoreError> {
    c.prepare_cached(
        "INSERT INTO links(src_key, dst_key, src, dst, created_at) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT DO NOTHING",
    )?
    .execute((src.key(), dst.key(), to_json(src)?, to_json(dst)?, ms(at)))?;
    Ok(())
}

fn reminders_for(c: &Connection, todo: &TodoId) -> Result<Vec<Reminder>, StoreError> {
    query_all(
        c,
        "SELECT data FROM reminders WHERE todo_id = ?1 ORDER BY id",
        [todo.as_str()],
    )
}

type NotificationParams = (String, String, i64, Option<i64>, Option<i64>, String);

fn notification_params(n: &Notification) -> Result<NotificationParams, StoreError> {
    Ok((
        n.id.0.clone(),
        n.dedupe_key.clone(),
        ms(n.created_at),
        n.read_at.map(ms),
        n.resolved_at.map(ms),
        to_json(n)?,
    ))
}

fn recent_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<(String, String, i64)> {
    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
}

fn recent_item(
    c: &Connection,
    (target, title, last): (String, String, i64),
    pinned: bool,
) -> Result<RecentItem, StoreError> {
    let target: EntityRef = serde_json::from_str(&target)?;
    let state = match &target {
        EntityRef::Pr(pr) => query_one::<PrSnapshot, _>(
            c,
            "SELECT data FROM pr_snapshots WHERE key = ?1",
            [pr.to_string()],
        )?
        .map(|s| s.remote_state()),
        _ => None,
    };
    Ok(RecentItem {
        target,
        title,
        state,
        last_visited: from_ms(last)?,
        pinned,
    })
}

pub(crate) fn from_ms(v: i64) -> Result<Timestamp, StoreError> {
    chrono::DateTime::from_timestamp_millis(v)
        .ok_or_else(|| StoreError::Other(format!("bad timestamp {v}")))
}

fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}
