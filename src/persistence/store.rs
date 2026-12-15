// Copyright 2021 Paolo Galeone <nessuno@nerdz.eu>
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//    http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! All the queries executed by `RaF`. Every function receives a plain
//! `rusqlite::Connection`, hence these functions are independent from
//! Telegram and they can be tested against an in-memory database.

use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Result, Row};

use crate::persistence::types::{Audience, Channel, Contest, Rank, RankContest, User};

const CONTEST_COLUMNS: &str = "contests.id, contests.name, contests.prize, contests.end, \
                               contests.started_at, contests.stopped, contests.chan";

const USER_COLUMNS: &str = "users.id, users.first_name, users.last_name, users.username";

const CHANNEL_COLUMNS: &str = "channels.id, channels.registered_by, channels.link, channels.name";

/// Common table expression that ranks every user (source) inside every contest.
/// The user with more invitations is the first one. In case of a tie, the
/// user that reached the number of invitations first, wins.
const RANKED: &str = "WITH counts AS (
    SELECT contest, source, COUNT(*) AS invites, MAX(date) AS last_invite
    FROM invitations GROUP BY contest, source
), ranked AS (
    SELECT contest, source, invites,
        ROW_NUMBER() OVER (
            PARTITION BY contest ORDER BY invites DESC, last_invite ASC, source ASC
        ) AS rank
    FROM counts
)";

fn contest_from_row(row: &Row, offset: usize) -> Result<Contest> {
    Ok(Contest {
        id: row.get(offset)?,
        name: row.get(offset + 1)?,
        prize: row.get(offset + 2)?,
        end: row.get(offset + 3)?,
        started_at: row.get(offset + 4)?,
        stopped: row.get(offset + 5)?,
        chan: row.get(offset + 6)?,
    })
}

fn user_from_row(row: &Row, offset: usize) -> Result<User> {
    Ok(User {
        id: row.get(offset)?,
        first_name: row.get(offset + 1)?,
        last_name: row.get(offset + 2)?,
        username: row.get(offset + 3)?,
    })
}

fn channel_from_row(row: &Row) -> Result<Channel> {
    Ok(Channel {
        id: row.get(0)?,
        registered_by: row.get(1)?,
        link: row.get(2)?,
        name: row.get(3)?,
    })
}

/// Inserts the user, or updates its data (names change over time) if already present.
///
/// # Errors
/// Returns the database error, if any.
pub fn upsert_user(conn: &Connection, user: &User) -> Result<()> {
    conn.execute(
        "INSERT INTO users(id, first_name, last_name, username) VALUES(?, ?, ?, ?)
        ON CONFLICT(id) DO UPDATE SET
        first_name = excluded.first_name,
        last_name = excluded.last_name,
        username = excluded.username",
        params![user.id, user.first_name, user.last_name, user.username],
    )?;
    Ok(())
}

/// Returns the user with the specified `id`, if any.
///
/// # Errors
/// Returns the database error, if any.
pub fn user(conn: &Connection, id: i64) -> Result<Option<User>> {
    conn.query_row(
        &format!("SELECT {USER_COLUMNS} FROM users WHERE id = ?"),
        params![id],
        |row| user_from_row(row, 0),
    )
    .optional()
}

/// Returns the complete list of owners. Owners are the users who registered a channel/group.
///
/// # Errors
/// Returns the database error, if any.
pub fn owners(conn: &Connection) -> Result<Vec<User>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT DISTINCT {USER_COLUMNS} FROM users \
        INNER JOIN channels ON users.id = channels.registered_by ORDER BY users.id"
    ))?;
    let users = stmt.query_map([], |row| user_from_row(row, 0))?;
    users.collect()
}

/// Returns true if the user registered at least a channel/group.
///
/// # Errors
/// Returns the database error, if any.
pub fn is_owner(conn: &Connection, user: i64) -> Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM channels WHERE registered_by = ?)",
        params![user],
        |row| row.get(0),
    )
}

/// Returns the channel with the specified `id`, if any.
///
/// # Errors
/// Returns the database error, if any.
pub fn channel(conn: &Connection, id: i64) -> Result<Option<Channel>> {
    conn.query_row(
        &format!("SELECT {CHANNEL_COLUMNS} FROM channels WHERE id = ?"),
        params![id],
        channel_from_row,
    )
    .optional()
}

/// Returns all the channels registered by `owner`.
///
/// # Errors
/// Returns the database error, if any.
pub fn channels_of(conn: &Connection, owner: i64) -> Result<Vec<Channel>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {CHANNEL_COLUMNS} FROM channels WHERE registered_by = ? ORDER BY id ASC"
    ))?;
    let channels = stmt.query_map(params![owner], channel_from_row)?;
    channels.collect()
}

/// Registers the channel to the `owner`. If the channel is already registered by the
/// same owner, its link and name are updated.
///
/// Returns `false` if the channel is already registered by another user (and nothing changes).
///
/// # Errors
/// Returns the database error, if any.
pub fn register_channel(conn: &Connection, chan: &Channel) -> Result<bool> {
    let changed = conn.execute(
        "INSERT INTO channels(id, registered_by, link, name) VALUES(?, ?, ?, ?)
        ON CONFLICT(id) DO UPDATE SET link = excluded.link, name = excluded.name
        WHERE channels.registered_by = excluded.registered_by",
        params![chan.id, chan.registered_by, chan.link, chan.name],
    )?;
    Ok(changed > 0)
}

/// Returns the contest with the specified `id`, if any.
///
/// # Errors
/// Returns the database error, if any.
pub fn contest(conn: &Connection, id: i64) -> Result<Option<Contest>> {
    conn.query_row(
        &format!("SELECT {CONTEST_COLUMNS} FROM contests WHERE id = ?"),
        params![id],
        |row| contest_from_row(row, 0),
    )
    .optional()
}

/// Returns all the contests of the channel `chan`, the most recent first.
///
/// # Errors
/// Returns the database error, if any.
pub fn contests_of(conn: &Connection, chan: i64) -> Result<Vec<Contest>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {CONTEST_COLUMNS} FROM contests WHERE chan = ? ORDER BY end DESC"
    ))?;
    let contests = stmt.query_map(params![chan], |row| contest_from_row(row, 0))?;
    contests.collect()
}

/// Inserts a new contest and returns its ID, or `None` if the channel
/// already has a contest with the same name.
///
/// # Errors
/// Returns the database error, if any.
pub fn insert_contest(conn: &Connection, contest: &Contest) -> Result<Option<i64>> {
    let inserted = conn.execute(
        "INSERT INTO contests(name, end, prize, chan) VALUES(?, ?, ?, ?) \
        ON CONFLICT(name, chan) DO NOTHING",
        params![contest.name, contest.end, contest.prize, contest.chan],
    )?;
    Ok((inserted > 0).then(|| conn.last_insert_rowid()))
}

/// Starts the contest, if not already started. Returns the started contest,
/// or `None` if the contest does not exist or it was already started.
///
/// # Errors
/// Returns the database error, if any.
pub fn start_contest(conn: &Connection, id: i64, now: DateTime<Utc>) -> Result<Option<Contest>> {
    conn.query_row(
        &format!(
            "UPDATE contests SET started_at = ? WHERE id = ? AND started_at IS NULL \
            RETURNING {}",
            CONTEST_COLUMNS.replace("contests.", "")
        ),
        params![now, id],
        |row| contest_from_row(row, 0),
    )
    .optional()
}

/// Stops the contest, if not already stopped. Returns the stopped contest,
/// or `None` if the contest does not exist or it was already stopped.
///
/// # Errors
/// Returns the database error, if any.
pub fn stop_contest(conn: &Connection, id: i64) -> Result<Option<Contest>> {
    conn.query_row(
        &format!(
            "UPDATE contests SET stopped = TRUE WHERE id = ? AND stopped IS FALSE \
            RETURNING {}",
            CONTEST_COLUMNS.replace("contests.", "")
        ),
        params![id],
        |row| contest_from_row(row, 0),
    )
    .optional()
}

/// Deletes the contest. Returns true if the contest has been deleted.
///
/// # Errors
/// Returns the database error, if any. A contest with some invitations can't be deleted.
pub fn delete_contest(conn: &Connection, id: i64) -> Result<bool> {
    Ok(conn.execute("DELETE FROM contests WHERE id = ?", params![id])? > 0)
}

/// Returns the ranking of the contest. The first element is the winner.
///
/// # Errors
/// Returns the database error, if any.
pub fn ranking(conn: &Connection, contest: i64) -> Result<Vec<Rank>> {
    let mut stmt = conn.prepare(&format!(
        "{RANKED} SELECT ranked.rank, ranked.invites, {USER_COLUMNS} FROM ranked \
        INNER JOIN users ON users.id = ranked.source \
        WHERE ranked.contest = ? ORDER BY ranked.rank ASC"
    ))?;
    let ranks = stmt.query_map(params![contest], |row| {
        Ok(Rank {
            rank: row.get(0)?,
            invites: row.get(1)?,
            user: user_from_row(row, 2)?,
        })
    })?;
    ranks.collect()
}

/// Returns the rank of the `user` in every contest the user participated, as an inviter.
///
/// # Errors
/// Returns the database error, if any.
pub fn user_ranks(conn: &Connection, user: i64) -> Result<Vec<RankContest>> {
    let mut stmt = conn.prepare(&format!(
        "{RANKED} SELECT ranked.rank, ranked.invites, {CONTEST_COLUMNS} FROM ranked \
        INNER JOIN contests ON contests.id = ranked.contest \
        WHERE ranked.source = ? ORDER BY contests.end DESC"
    ))?;
    let ranks = stmt.query_map(params![user], |row| {
        Ok(RankContest {
            rank: row.get(0)?,
            invites: row.get(1)?,
            c: contest_from_row(row, 2)?,
        })
    })?;
    ranks.collect()
}

/// Counts the invitations accepted in the contest.
///
/// # Errors
/// Returns the database error, if any.
pub fn count_invitations(conn: &Connection, contest: i64) -> Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM invitations WHERE contest = ?",
        params![contest],
        |row| row.get(0),
    )
}

/// Inserts a new (accepted) invitation.
///
/// # Errors
/// Returns the database error, if any (e.g. the invitation already exists).
pub fn insert_invitation(
    conn: &Connection,
    source: i64,
    dest: i64,
    chan: i64,
    contest: i64,
) -> Result<()> {
    conn.execute(
        "INSERT INTO invitations(source, dest, chan, contest) VALUES(?, ?, ?, ?)",
        params![source, dest, chan, contest],
    )?;
    Ok(())
}

/// Returns the users that joined the channel because of the contest.
///
/// # Errors
/// Returns the database error, if any.
pub fn invited_users(conn: &Connection, contest: i64) -> Result<Vec<i64>> {
    let mut stmt = conn.prepare("SELECT dest FROM invitations WHERE contest = ?")?;
    let users = stmt.query_map(params![contest], |row| row.get(0))?;
    users.collect()
}

/// Removes the invitation of the `dest` user for the contest.
///
/// # Errors
/// Returns the database error, if any.
pub fn remove_invitation(conn: &Connection, contest: i64, dest: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM invitations WHERE dest = ? AND contest = ?",
        params![dest, contest],
    )?;
    Ok(())
}

/// Marks the channel as the one being managed (the owner is creating a contest for it).
///
/// # Errors
/// Returns the database error, if any.
pub fn set_managed_channel(conn: &Connection, chan: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM being_managed_channels WHERE chan = ?",
        params![chan],
    )?;
    conn.execute(
        "INSERT INTO being_managed_channels(chan) VALUES(?)",
        params![chan],
    )?;
    Ok(())
}

/// Returns the last channel the `owner` started to manage, if any.
///
/// # Errors
/// Returns the database error, if any.
pub fn managed_channel_of(conn: &Connection, owner: i64) -> Result<Option<Channel>> {
    conn.query_row(
        &format!(
            "SELECT {CHANNEL_COLUMNS} FROM channels \
            INNER JOIN being_managed_channels ON channels.id = being_managed_channels.chan \
            WHERE channels.registered_by = ? ORDER BY being_managed_channels.id DESC LIMIT 1"
        ),
        params![owner],
        channel_from_row,
    )
    .optional()
}

/// Removes every channel of the `owner` from the being managed channels.
///
/// # Errors
/// Returns the database error, if any.
pub fn clear_managed_channels(conn: &Connection, owner: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM being_managed_channels WHERE chan IN \
        (SELECT id FROM channels WHERE registered_by = ?)",
        params![owner],
    )?;
    Ok(())
}

/// Adds the winner of the contest to the list of the users the owner should contact.
///
/// # Errors
/// Returns the database error, if any.
pub fn add_winner_to_contact(
    conn: &Connection,
    winner: i64,
    owner: i64,
    contest: i64,
) -> Result<()> {
    conn.execute(
        "INSERT INTO being_contacted_users(user, owner, contest) VALUES(?, ?, ?)",
        params![winner, owner, contest],
    )?;
    Ok(())
}

/// Returns the (`being_contacted_users.id`, winner) pair of the last winner
/// the `owner` still has to contact, if any.
///
/// # Errors
/// Returns the database error, if any.
pub fn winner_to_contact(conn: &Connection, owner: i64) -> Result<Option<(i64, User)>> {
    conn.query_row(
        &format!(
            "SELECT being_contacted_users.id, {USER_COLUMNS} FROM users \
            INNER JOIN being_contacted_users ON users.id = being_contacted_users.user \
            WHERE being_contacted_users.owner = ? AND being_contacted_users.contacted IS FALSE \
            ORDER BY being_contacted_users.id DESC LIMIT 1"
        ),
        params![owner],
        |row| Ok((row.get(0)?, user_from_row(row, 1)?)),
    )
    .optional()
}

/// Marks as contacted the `being_contacted_users` row with the specified `id`.
///
/// # Errors
/// Returns the database error, if any.
pub fn mark_contacted(conn: &Connection, id: i64) -> Result<()> {
    conn.execute(
        "UPDATE being_contacted_users SET contacted = TRUE WHERE id = ?",
        params![id],
    )?;
    Ok(())
}

/// Returns the IDs of the chats (users and/or channels) the broadcast message
/// should be sent to.
///
/// # Errors
/// Returns the database error, if any.
pub fn broadcast_recipients(conn: &Connection, audience: Audience) -> Result<Vec<i64>> {
    let query = match audience {
        Audience::All => "SELECT id FROM users UNION SELECT id FROM channels",
        Audience::Owners => "SELECT DISTINCT registered_by FROM channels",
        Audience::ContestCreators => {
            "SELECT DISTINCT channels.registered_by FROM channels \
            INNER JOIN contests ON contests.chan = channels.id"
        }
    };
    let mut stmt = conn.prepare(query)?;
    let ids = stmt.query_map([], |row| row.get(0))?;
    ids.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::db::SCHEMA;
    use chrono::Duration;

    const CHAN: i64 = -1_001_234_567_890;
    const OWNER: i64 = 1;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=1;").unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        for id in 1..=10 {
            upsert_user(
                &conn,
                &User {
                    id,
                    first_name: format!("user{id}"),
                    last_name: None,
                    username: None,
                },
            )
            .unwrap();
        }
        assert!(register_channel(
            &conn,
            &Channel {
                id: CHAN,
                registered_by: OWNER,
                link: "https://t.me/chan".to_string(),
                name: "chan".to_string(),
            },
        )
        .unwrap());
        conn
    }

    fn new_contest(conn: &Connection, name: &str) -> i64 {
        insert_contest(
            conn,
            &Contest {
                id: -1,
                name: name.to_string(),
                prize: "prize".to_string(),
                end: Utc::now() + Duration::days(1),
                started_at: None,
                stopped: false,
                chan: CHAN,
            },
        )
        .unwrap()
        .unwrap()
    }

    /// Inserts an invitation with an explicit date
    fn invite(conn: &Connection, source: i64, dest: i64, contest: i64, date: &str) {
        conn.execute(
            "INSERT INTO invitations(source, dest, chan, contest, date) VALUES(?, ?, ?, ?, ?)",
            params![source, dest, CHAN, contest, date],
        )
        .unwrap();
    }

    #[test]
    fn upsert_user_updates_names() {
        let conn = db();
        let mut u = user(&conn, 2).unwrap().unwrap();
        assert_eq!(u.username, None);
        u.username = Some("new".to_string());
        upsert_user(&conn, &u).unwrap();
        assert_eq!(
            user(&conn, 2).unwrap().unwrap().username.as_deref(),
            Some("new")
        );
        assert_eq!(user(&conn, 42).unwrap(), None);
    }

    #[test]
    fn channel_registration_does_not_steal_channels() {
        let conn = db();
        let mut chan = channel(&conn, CHAN).unwrap().unwrap();

        // Same owner: update
        chan.name = "renamed".to_string();
        assert!(register_channel(&conn, &chan).unwrap());
        assert_eq!(channel(&conn, CHAN).unwrap().unwrap().name, "renamed");

        // Another user: refused, nothing changes
        let stolen = Channel {
            registered_by: 2,
            name: "stolen".to_string(),
            ..chan
        };
        assert!(!register_channel(&conn, &stolen).unwrap());
        let chan = channel(&conn, CHAN).unwrap().unwrap();
        assert_eq!(chan.registered_by, OWNER);
        assert_eq!(chan.name, "renamed");

        assert!(is_owner(&conn, OWNER).unwrap());
        assert!(!is_owner(&conn, 2).unwrap());
        assert_eq!(channels_of(&conn, OWNER).unwrap().len(), 1);
        assert_eq!(owners(&conn).unwrap().len(), 1);
    }

    #[test]
    fn ranking_puts_who_invited_more_first() {
        let conn = db();
        let c = new_contest(&conn, "c1");
        // user 2: 1 invite, user 3: 3 invites, user 4: 2 invites
        invite(&conn, 2, 5, c, "2025-01-01 10:00:00");
        invite(&conn, 3, 6, c, "2025-01-01 10:00:00");
        invite(&conn, 3, 7, c, "2025-01-01 10:01:00");
        invite(&conn, 3, 8, c, "2025-01-01 10:02:00");
        invite(&conn, 4, 9, c, "2025-01-01 10:00:00");
        invite(&conn, 4, 10, c, "2025-01-01 10:03:00");

        let rank = ranking(&conn, c).unwrap();
        let summary: Vec<(i64, i64, i64)> = rank
            .iter()
            .map(|r| (r.rank, r.user.id, r.invites))
            .collect();
        assert_eq!(summary, vec![(1, 3, 3), (2, 4, 2), (3, 2, 1)]);
    }

    #[test]
    fn ranking_tie_is_won_by_who_reached_the_count_first() {
        let conn = db();
        let c = new_contest(&conn, "c1");
        invite(&conn, 2, 5, c, "2025-01-01 10:00:00");
        invite(&conn, 2, 6, c, "2025-01-01 12:00:00");
        invite(&conn, 3, 7, c, "2025-01-01 10:00:00");
        invite(&conn, 3, 8, c, "2025-01-01 11:00:00");

        let rank = ranking(&conn, c).unwrap();
        assert_eq!(rank[0].user.id, 3);
        assert_eq!(rank[1].user.id, 2);
    }

    #[test]
    fn user_ranks_are_computed_per_contest() {
        let conn = db();
        let c1 = new_contest(&conn, "c1");
        let c2 = new_contest(&conn, "c2");
        // contest 1: user 2 wins (2 invites), user 3 second (1 invite)
        invite(&conn, 2, 5, c1, "2025-01-01 10:00:00");
        invite(&conn, 2, 6, c1, "2025-01-01 10:00:00");
        invite(&conn, 3, 7, c1, "2025-01-01 10:00:00");
        // contest 2: user 3 is alone, hence first
        invite(&conn, 3, 8, c2, "2025-01-01 10:00:00");

        let mut ranks: Vec<(i64, i64, i64)> = user_ranks(&conn, 3)
            .unwrap()
            .into_iter()
            .map(|r| (r.c.id, r.rank, r.invites))
            .collect();
        ranks.sort_unstable();
        assert_eq!(ranks, vec![(c1, 2, 1), (c2, 1, 1)]);

        let ranks = user_ranks(&conn, 2).unwrap();
        assert_eq!(ranks.len(), 1);
        assert_eq!((ranks[0].c.id, ranks[0].rank), (c1, 1));

        assert!(user_ranks(&conn, 9).unwrap().is_empty());
    }

    #[test]
    fn contest_lifecycle() {
        let conn = db();
        let id = new_contest(&conn, "c1");
        // Same name in the same channel: not inserted, and no error
        assert_eq!(
            insert_contest(&conn, &contest(&conn, id).unwrap().unwrap()).unwrap(),
            None
        );
        assert_eq!(contests_of(&conn, CHAN).unwrap().len(), 1);
        // Same name in another channel: inserted
        register_channel(
            &conn,
            &Channel {
                id: CHAN - 1,
                registered_by: OWNER,
                link: "https://t.me/other".to_string(),
                name: "other".to_string(),
            },
        )
        .unwrap();
        let mut other = contest(&conn, id).unwrap().unwrap();
        other.chan = CHAN - 1;
        assert!(insert_contest(&conn, &other).unwrap().is_some());

        let c = contest(&conn, id).unwrap().unwrap();
        assert_eq!(c.chan, CHAN);
        assert!(c.started_at.is_none());
        assert!(!c.stopped);
        assert_eq!(contest(&conn, id + 100).unwrap(), None);

        let now = Utc::now();
        let started = start_contest(&conn, id, now).unwrap().unwrap();
        assert_eq!(started.started_at, Some(now));
        assert_eq!(started.name, "c1");
        // Can't start twice
        assert_eq!(start_contest(&conn, id, now).unwrap(), None);

        invite(&conn, 2, 3, id, "2025-01-01 10:00:00");
        assert_eq!(count_invitations(&conn, id).unwrap(), 1);
        // Can't delete a contest with participants
        assert!(delete_contest(&conn, id).is_err());

        let stopped = stop_contest(&conn, id).unwrap().unwrap();
        assert!(stopped.stopped);
        assert_eq!(stopped.started_at, Some(now));
        // Can't stop twice
        assert_eq!(stop_contest(&conn, id).unwrap(), None);
        assert_eq!(contests_of(&conn, CHAN).unwrap().len(), 1);

        let other = new_contest(&conn, "c2");
        assert!(delete_contest(&conn, other).unwrap());
        assert!(!delete_contest(&conn, other).unwrap());
    }

    #[test]
    fn invitations() {
        let conn = db();
        let c = new_contest(&conn, "c1");
        insert_invitation(&conn, 2, 3, CHAN, c).unwrap();
        // duplicated
        assert!(insert_invitation(&conn, 2, 3, CHAN, c).is_err());
        // self invitation
        assert!(insert_invitation(&conn, 2, 2, CHAN, c).is_err());
        insert_invitation(&conn, 2, 4, CHAN, c).unwrap();

        let mut users = invited_users(&conn, c).unwrap();
        users.sort_unstable();
        assert_eq!(users, vec![3, 4]);
        remove_invitation(&conn, c, 3).unwrap();
        assert_eq!(invited_users(&conn, c).unwrap(), vec![4]);
    }

    #[test]
    fn managed_channels() {
        let conn = db();
        assert_eq!(managed_channel_of(&conn, OWNER).unwrap(), None);
        set_managed_channel(&conn, CHAN).unwrap();
        set_managed_channel(&conn, CHAN).unwrap();
        assert_eq!(managed_channel_of(&conn, OWNER).unwrap().unwrap().id, CHAN);
        // other users can't see channels managed by OWNER
        assert_eq!(managed_channel_of(&conn, 2).unwrap(), None);
        clear_managed_channels(&conn, OWNER).unwrap();
        assert_eq!(managed_channel_of(&conn, OWNER).unwrap(), None);
    }

    #[test]
    fn winner_contact() {
        let conn = db();
        let c = new_contest(&conn, "c1");
        assert!(winner_to_contact(&conn, OWNER).unwrap().is_none());
        add_winner_to_contact(&conn, 2, OWNER, c).unwrap();
        let (id, winner) = winner_to_contact(&conn, OWNER).unwrap().unwrap();
        assert_eq!(winner.id, 2);
        assert!(winner_to_contact(&conn, 3).unwrap().is_none());
        mark_contacted(&conn, id).unwrap();
        assert!(winner_to_contact(&conn, OWNER).unwrap().is_none());
    }

    #[test]
    fn broadcast_audiences() {
        let conn = db();
        // user 2 owns a second channel, without contests
        register_channel(
            &conn,
            &Channel {
                id: -42,
                registered_by: 2,
                link: "https://t.me/other".to_string(),
                name: "other".to_string(),
            },
        )
        .unwrap();

        let ids = broadcast_recipients(&conn, Audience::All).unwrap();
        assert_eq!(ids.len(), 12);
        assert!(ids.contains(&CHAN));

        let mut owners = broadcast_recipients(&conn, Audience::Owners).unwrap();
        owners.sort_unstable();
        assert_eq!(owners, vec![OWNER, 2]);

        assert!(broadcast_recipients(&conn, Audience::ContestCreators)
            .unwrap()
            .is_empty());
        new_contest(&conn, "c1");
        new_contest(&conn, "c2");
        assert_eq!(
            broadcast_recipients(&conn, Audience::ContestCreators).unwrap(),
            vec![OWNER]
        );
    }
}
