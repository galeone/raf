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

use std::str::FromStr;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use chrono::DateTime;
use chrono::Utc;
use r2d2_sqlite::SqliteConnectionManager;
use typemap::Key;

/// A User is a human using the bot
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    /// User unique ID, Telegram generated
    pub id: i64,
    /// User first name, mandatory from telegram API
    pub first_name: String,
    /// User last name, optional
    pub last_name: Option<String>,
    /// User username, optional
    pub username: Option<String>,
}

/// The Channel structure is used for identifying both
/// channels and (super)groups, since they have the very same attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    /// Channel unique ID, Telegram generated.
    pub id: i64,
    /// User unique ID, the user that registered the channel to the bot.
    /// Almost always the channel creator.
    pub registered_by: i64,
    /// The invitation link for the channel. Can be the user-decided one
    /// or the private-link Telegram generated.
    pub link: String,
    /// Channel name
    pub name: String,
}

/// A reference to the user that's currently managing a channel.
#[derive(Debug)]
pub struct BeingManagedChannel {
    /// User unique ID
    pub chan: i64,
}

/// An invitation sent from source, to dest, for the chan.
#[derive(Debug)]
pub struct Invite {
    /// Invitation unique ID, locally generated
    pub id: i64,
    /// Whenever the invitation has been created
    pub date: DateTime<Utc>,
    /// The user who's inviting
    pub source: i64,
    /// The user who's being invited
    pub dest: i64,
    /// The channel dest user is being invited into
    pub chan: i64,
}

/// A referral based strategy contest
#[derive(Debug, Clone, PartialEq)]
pub struct Contest {
    /// Contest unique ID, locally generated
    pub id: i64,
    /// Contest name, unique and locally generated
    pub name: String,
    /// The prize the owner of the `chan` wants to give to the contest's winner
    pub prize: String,
    /// Contest end date and time. Invitations received after the end date
    /// won't generate an increase in the ranking.
    pub end: DateTime<Utc>,
    /// Whenever the contest's owner decided to start the Contest
    pub started_at: Option<DateTime<Utc>>,
    /// True if the user decided to stop this contest.
    pub stopped: bool,
    /// The channel ID for this contest
    pub chan: i64,
}

/// Helper struct containing a rank ID and a Contest
#[derive(Debug)]
pub struct RankContest {
    /// A user rank (position)
    pub rank: i64,
    /// Number of invitations sent by the user in the contest
    pub invites: i64,
    /// The contest associated
    pub c: Contest,
}

/// Rank is like a row in a ranking table.
#[derive(Debug, Clone)]
pub struct Rank {
    /// The position in the chart
    pub rank: i64,
    /// Number of invitations sent by this user
    pub invites: i64,
    /// The user that is in `rank` position because it sent `invites` invitations
    pub user: User,
}

/// Unique type for a `typemap::Key` used to fetch from the Telexide context
/// the `r2d2::Pool<SqliteConnectionManager>`
pub struct DBKey;
impl Key for DBKey {
    type Value = r2d2::Pool<SqliteConnectionManager>;
}

/// Unique type for a `typemap::Key` used to fetch from the Telexide context
/// the bot name, without accessing in this way to the `env`.
pub struct NameKey;
impl Key for NameKey {
    type Value = String;
}

/// The recipients of a broadcast message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    /// Every user and channel known by the bot
    All,
    /// The users that registered at least a channel/group
    Owners,
    /// The users that created at least a contest
    ContestCreators,
}

impl Audience {
    /// Every possible audience
    pub const ALL: [Audience; 3] = [Audience::All, Audience::Owners, Audience::ContestCreators];

    /// The name of the audience, as used in the `/broadcast` command.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Audience::All => "all",
            Audience::Owners => "owners",
            Audience::ContestCreators => "creators",
        }
    }
}

impl FromStr for Audience {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Audience::ALL
            .into_iter()
            .find(|audience| audience.name() == s)
            .ok_or_else(|| format!("unknown audience: {s}"))
    }
}

/// The configuration of the broadcast mode.
#[derive(Debug)]
pub struct BroadcastConfig {
    /// The secret code (printed in the logs at startup) that must be part of the
    /// `/broadcast` command: in this way only who started the bot can broadcast.
    pub code: String,
    /// True once the message has been broadcasted: it can be sent only once per run.
    pub sent: AtomicBool,
}

/// Unique type for a `typemap::Key` used to fetch from the Telexide context
/// the `BroadcastConfig`.
pub struct BroadcastKey;
impl Key for BroadcastKey {
    type Value = Arc<BroadcastConfig>;
}
