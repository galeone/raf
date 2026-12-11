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

use chrono::{DateTime, Utc};
use log::{error, info};
use telexide_fork::{api::types::GetChatMember, prelude::*};

use crate::persistence::{
    store,
    types::{Contest, Rank},
};
use crate::telegram::{channels::is_member, db};

/// Returns the `Contest` with the specified `id`, if exists.
///
/// # Arguments
/// * `ctx` - Telexide context
/// * `id` - The ID (`RaF` generated) of the contest to search.
#[must_use]
pub fn get(ctx: &Context, id: i64) -> Option<Contest> {
    store::contest(&db(ctx), id).unwrap_or_else(|err| {
        error!("[contests::get] {err}");
        None
    })
}

/// Returns all the `Contest` created for the channel with ID `id`.
///
/// # Arguments
/// * `ctx` - Telexide context
/// * `chan` - The ID (Telegram generated) of the Channel.
#[must_use]
pub fn get_all(ctx: &Context, chan: i64) -> Vec<Contest> {
    store::contests_of(&db(ctx), chan).unwrap_or_else(|err| {
        error!("[contests::get_all] {err}");
        vec![]
    })
}

/// Returns rank for the `contest`, already ordered by number of invites accepted in descending
/// order (the first element is the winner).
///
/// # Arguments
/// * `ctx` - Telexide context
/// * `contest` - The `Contest` under examination
#[must_use]
pub fn ranking(ctx: &Context, contest: &Contest) -> Vec<Rank> {
    store::ranking(&db(ctx), contest.id).unwrap_or_else(|err| {
        error!("[contests::ranking] {err}");
        vec![]
    })
}

/// Possible errors while creating a Contest
#[derive(Debug, Clone)]
pub enum Error {
    /// Error while parsing the user inserted date
    ParseError(chrono::format::ParseError),
    /// Generic error we want to report to the user as a string
    GenericError(String),
}

impl From<chrono::format::ParseError> for Error {
    /// Returns `Error::ParseError`
    fn from(error: chrono::format::ParseError) -> Error {
        Error::ParseError(error)
    }
}

impl From<String> for Error {
    /// Returns `Error::GenericError`
    fn from(error: String) -> Error {
        Error::GenericError(error)
    }
}

impl std::fmt::Display for Error {
    /// Format all the possible errors
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::ParseError(error) => write!(f, "DateTime parse {error}"),
            Error::GenericError(error) => write!(f, "{error}"),
        }
    }
}

/// Splits the user inserted `text` in its non-empty (trimmed) lines.
#[must_use]
pub fn lines(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect()
}

/// Parses the end date of a contest. The user input is `YYYY-MM-DD hh:mm TZ`
/// (seconds are optional).
///
/// # Errors
/// Returns the parse error.
pub fn parse_end_date(text: &str) -> Result<DateTime<Utc>, chrono::format::ParseError> {
    let elements = text.split_whitespace().collect::<Vec<&str>>();
    // 0: YYYY-MM-DD
    // 1: hh:mm (or hh:mm:ss)
    // 2: TZ
    let normalized = match elements.as_slice() {
        [date, time, tz] if time.matches(':').count() == 1 => format!("{date} {time}:00 {tz}"),
        _ => elements.join(" "),
    };
    Ok(DateTime::parse_from_str(&normalized, "%Y-%m-%d %H:%M:%S %#z")?.into())
}

/// Parse the input `text` and creates a valid `Contest` associated to the chan.
///
/// The text must contain 3 (non empty) lines:
/// ```text
/// contest name
/// end date (YYYY-MM-DD hh:mm TZ)
/// prize
/// ```
///
/// # Arguments
///
/// * `text` - A string slice holding the user inserted text
/// * `chan` - The channel to associate with the Contest in case of success
///
/// # Errors
/// If the parsing from text fails for whatever reason, it returns an `Error`
/// that contains a detail. In case of failed parsing, it's a `Error::ParseError(e)`
/// otherwise is a `Error::GenericError(s)` with a string containing the reason
/// of the failure.
pub fn from_text(text: &str, chan: i64) -> Result<Contest, Error> {
    let rows = lines(text);
    if rows.len() != 3 {
        return Err(format!("expected 3 lines, got: {}", rows.len()).into());
    }
    let end = parse_end_date(rows[1])?;
    if end < Utc::now() {
        return Err("End date can't be in the past".to_string().into());
    }
    Ok(Contest {
        id: -1,
        end,
        name: rows[0].to_string(),
        prize: rows[2].to_string(),
        chan,
        stopped: false,
        started_at: None,
    })
}

/// Count the users that participated to the `contest`
///
/// # Arguments
///
/// * `ctx`: The telexide ctx, used to get the db
/// * `contest`: The Contest under examination
#[must_use]
pub fn count_users(ctx: &Context, contest: &Contest) -> i64 {
    store::count_invitations(&db(ctx), contest.id).unwrap_or_else(|err| {
        error!("[contests::count_users] {err}");
        -1
    })
}

/// Function to call to verify that the joined users are still in the channel.
/// The invitations of the users that left the channel are removed.
///
/// NOTE: this function is async because it uses the async `ctx.api.get_chat_member`
/// function to check if the user is still inside the channel referenced by the `contest`.
///
/// # Arguments
/// * `ctx`: The Telexide context, used to get the db
/// * `contest`: The Contest under examination
pub async fn validate_users(ctx: &Context, contest: &Contest) {
    let users = store::invited_users(&db(ctx), contest.id).unwrap_or_else(|err| {
        error!("[users validation] {err}");
        vec![]
    });

    for user in users {
        let member = ctx
            .api
            .get_chat_member(GetChatMember {
                chat_id: contest.chan,
                user_id: user,
            })
            .await;

        // NOTE: getChatMember returns a ChatMember (with status left) also for
        // the users that left the chat. In case of error, we keep the user:
        // it's better to keep a user that left, than removing a legit one.
        match member {
            Ok(member) if !is_member(&member) => {
                info!(
                    "[users validation] user {} left {}: removing invitation",
                    user, contest.chan
                );
                if let Err(err) = store::remove_invitation(&db(ctx), contest.id, user) {
                    error!("[users validation] {err}");
                }
            }
            Ok(_) => {}
            Err(err) => error!("[users validation] get_chat_member {user}: {err}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[test]
    fn parse_dates() {
        let d = parse_end_date("2030-01-28 20:00 +01").unwrap();
        assert_eq!(d.to_rfc3339(), "2030-01-28T19:00:00+00:00");
        let d = parse_end_date("2030-01-28 20:00:30 -0230").unwrap();
        assert_eq!(d.to_rfc3339(), "2030-01-28T22:30:30+00:00");
        let d = parse_end_date("  2030-01-28   20:00  +00:00 ").unwrap();
        assert_eq!(d.to_rfc3339(), "2030-01-28T20:00:00+00:00");
        assert!(parse_end_date("2030-01-28 20:00").is_err());
        assert!(parse_end_date("28/01/2030 20:00 +01").is_err());
        assert!(parse_end_date("").is_err());
    }

    #[test]
    fn contest_from_text() {
        let c = from_text(
            "\nMy contest \n2099-01-28 20:00 +01\nAmazon 50€ Gift Card\n\n",
            42,
        )
        .unwrap();
        assert_eq!(c.name, "My contest");
        assert_eq!(c.prize, "Amazon 50€ Gift Card");
        assert_eq!(c.chan, 42);
        assert_eq!(c.end.to_rfc3339(), "2099-01-28T19:00:00+00:00");
        assert!(c.started_at.is_none());
        assert!(!c.stopped);

        // windows line endings
        assert!(from_text("a\r\n2099-01-28 20:00 +01\r\nb", 1).is_ok());
    }

    #[test]
    fn contest_from_invalid_text() {
        assert!(matches!(
            from_text("name\n2099-01-28 20:00 +01", 1),
            Err(Error::GenericError(_))
        ));
        assert!(matches!(
            from_text("name\n2099-01-28 20:00 +01\nprize\nmore", 1),
            Err(Error::GenericError(_))
        ));
        assert!(matches!(
            from_text("name\nnot a date\nprize", 1),
            Err(Error::ParseError(_))
        ));
        let past = (Utc::now() - Duration::days(1)).format("%Y-%m-%d %H:%M +00");
        assert!(matches!(
            from_text(&format!("name\n{past}\nprize"), 1),
            Err(Error::GenericError(_))
        ));
    }
}
