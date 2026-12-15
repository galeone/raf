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
use std::fmt::Write;
use tabular::{Row, Table};
use telexide_fork::model::{Chat, ReplyMarkup, UpdateContent};
use telexide_fork::{
    api::types::{GetChatMember, PinChatMessage, SendMessage},
    prelude::*,
};
use tokio::time::{sleep, Duration};

use crate::persistence::{
    store,
    types::{Channel, Contest},
};
use crate::telegram::{
    bot_name, channels,
    commands::{display_name, rank_label, start},
    contests, db,
    links::{bot_link, join_param},
    messages::{
        button, delete_message, display_main_commands, display_manage_menu, escape_markdown,
        keyboard, markdown_link, remove_loading_icon, send_markdown, send_text,
    },
    users,
};

/// The actions that can be triggered by the buttons sent by `RaF`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallbackAction {
    /// Invitation accepted (from `source`, to join `chan` for the `contest`)
    Accept {
        source: i64,
        chan: i64,
        contest: i64,
    },
    /// Invitation refused
    Refuse,
    /// Show the manage menu of the channel
    Manage(i64),
    /// Back to the main menu
    Main(i64),
    /// Create a new contest for the channel
    Create(i64),
    /// Show the contests that can be deleted
    Delete(i64),
    /// Show the contests that can be started
    Start(i64),
    /// Show the contests that can be stopped
    Stop(i64),
    /// List the contests of the channel
    List(i64),
    /// Delete the contest
    DeleteContest { chan: i64, contest: i64 },
    /// Start the contest
    StartContest { chan: i64, contest: i64 },
    /// Stop the contest
    StopContest { chan: i64, contest: i64 },
}

impl CallbackAction {
    /// Parses the callback data. Returns `None` if the data is not valid.
    #[must_use]
    pub fn parse(data: &str) -> Option<Self> {
        let mut iter = data.split_ascii_whitespace();
        let command = iter.next()?;
        let mut numbers = Vec::new();
        for token in iter {
            numbers.push(token.parse::<i64>().ok()?);
        }
        Some(match (command, numbers.as_slice()) {
            // NOTE: the dest user is ignored, the user is always who pressed the button
            ("\u{2705}", &[source, _dest, chan, contest]) => Self::Accept {
                source,
                chan,
                contest,
            },
            ("\u{274c}", &[]) => Self::Refuse,
            ("manage", &[chan]) => Self::Manage(chan),
            ("main", &[chan]) => Self::Main(chan),
            ("create", &[chan]) => Self::Create(chan),
            ("delete", &[chan]) => Self::Delete(chan),
            ("start", &[chan]) => Self::Start(chan),
            ("stop", &[chan]) => Self::Stop(chan),
            ("list", &[chan]) => Self::List(chan),
            ("delete_contest", &[chan, contest]) => Self::DeleteContest { chan, contest },
            ("start_contest", &[chan, contest]) => Self::StartContest { chan, contest },
            ("stop_contest", &[chan, contest]) => Self::StopContest { chan, contest },
            _ => return None,
        })
    }

    /// Returns the channel the action refers to, if any.
    #[must_use]
    pub fn chan(&self) -> Option<i64> {
        match *self {
            Self::Refuse => None,
            Self::Accept { chan, .. }
            | Self::Manage(chan)
            | Self::Main(chan)
            | Self::Create(chan)
            | Self::Delete(chan)
            | Self::Start(chan)
            | Self::Stop(chan)
            | Self::List(chan)
            | Self::DeleteContest { chan, .. }
            | Self::StartContest { chan, .. }
            | Self::StopContest { chan, .. } => Some(chan),
        }
    }

    /// Returns true if the action can be executed only by the owner of the channel.
    #[must_use]
    pub fn requires_ownership(&self) -> bool {
        !matches!(self, Self::Accept { .. } | Self::Refuse | Self::Main(_))
    }
}

/// Information about the callback being handled.
struct Callback<'a> {
    ctx: &'a Context,
    /// The callback query ID
    id: String,
    /// The chat that contains the message with the pressed button
    chat_id: i64,
    /// The message with the pressed button
    parent_message: i64,
    /// The user that pressed the button
    sender_id: i64,
}

impl Callback<'_> {
    /// Removes the loading icon, showing the `text` in an alert (if any).
    async fn answer(&self, text: Option<&str>) {
        remove_loading_icon(self.ctx, &self.id, text).await;
    }

    /// Deletes the message containing the pressed button.
    async fn delete_parent(&self) {
        delete_message(self.ctx, self.chat_id, self.parent_message).await;
    }

    /// Shows the manage menu and removes the message containing the pressed button.
    async fn back_to_manage_menu(&self, chan: &Channel) {
        display_manage_menu(self.ctx, self.chat_id, chan).await;
        self.delete_parent().await;
    }

    /// Sends a message with the `text` and a button for each contest.
    /// Every button sends `<action> <chan id> <contest id>`.
    async fn select_contest(&self, text: &str, action: &str, chan: &Channel, contests: &[Contest]) {
        let mut reply = SendMessage::new(self.sender_id, text);
        let buttons: Vec<_> = contests
            .iter()
            .map(|c| button(&c.name, &format!("{action} {} {}", chan.id, c.id)))
            .collect();
        reply.set_reply_markup(&ReplyMarkup::InlineKeyboardMarkup(keyboard(&buttons)));
        if let Err(err) = self.ctx.api.send_message(reply).await {
            error!("[{action} send] {err}");
        }
        self.answer(None).await;
        self.delete_parent().await;
    }
}

/// Callback function invoked every time Telegram sends a callback message.
/// It implements the FSM for the contests management. It alwasy refers to a chan.
///
/// # Arguments
/// * `ctx` - Telexide context
/// * `update` - The update message received
#[prepare_listener]
pub async fn callback(ctx: Context, update: Update) {
    let UpdateContent::CallbackQuery(ref callback) = update.content else {
        return;
    };
    let Some(message) = callback.message.as_ref() else {
        remove_loading_icon(&ctx, &callback.id, None).await;
        return;
    };
    let cb = Callback {
        ctx: &ctx,
        id: callback.id.clone(),
        chat_id: message.chat.get_id(),
        parent_message: message.message_id,
        sender_id: callback.from.id,
    };

    let data = callback.data.clone().unwrap_or_default();
    let Some(action) = CallbackAction::parse(&data) else {
        // Anyway, on no-sense command reply with the empty message
        // to remove the loading icon next to the button
        info!("[callback handler] invalid callback data: {data}");
        cb.answer(None).await;
        return;
    };

    let chan_id = match action {
        CallbackAction::Refuse => {
            cb.answer(Some("Ok, doing nothing.")).await;
            cb.delete_parent().await;
            return;
        }
        CallbackAction::Main(_) => {
            cb.answer(None).await;
            cb.delete_parent().await;
            display_main_commands(&ctx, cb.sender_id).await;
            return;
        }
        // All the other actions refer to a channel
        _ => action.chan().unwrap_or_default(),
    };

    let Some(chan) = channels::get(&ctx, chan_id) else {
        cb.answer(Some("This group/channel is not registered."))
            .await;
        return;
    };

    if action.requires_ownership() && chan.registered_by != cb.sender_id {
        error!(
            "[callback handler] user {} tried to {:?} without owning the channel",
            cb.sender_id, action
        );
        cb.answer(Some("You are not the owner of this group/channel."))
            .await;
        return;
    }

    // always check for the bot being administrator of the chan.
    // In case of errors, admins sends a message to the user
    // and this list is empty.
    if channels::admins(&ctx, chan.id, cb.sender_id)
        .await
        .is_empty()
    {
        cb.answer(None).await;
        return;
    }

    match action {
        CallbackAction::Accept {
            source, contest, ..
        } => accept(&cb, &chan, source, contest).await,
        CallbackAction::Manage(_) => {
            cb.answer(None).await;
            cb.back_to_manage_menu(&chan).await;
        }
        CallbackAction::Start(_) => {
            let contests = contests::get_all(&ctx, chan.id)
                .into_iter()
                .filter(|c| c.started_at.is_none())
                .collect::<Vec<Contest>>();
            if contests.is_empty() {
                cb.answer(Some("You have no contests to start!")).await;
            } else {
                cb.select_contest(
                    "Select the contest to start",
                    "start_contest",
                    &chan,
                    &contests,
                )
                .await;
            }
        }
        CallbackAction::Stop(_) => {
            let contests = contests::get_all(&ctx, chan.id)
                .into_iter()
                .filter(|c| c.started_at.is_some() && !c.stopped)
                .collect::<Vec<Contest>>();
            if contests.is_empty() {
                cb.answer(Some("You have no contests to stop!")).await;
            } else {
                cb.select_contest(
                    "Select the contest to stop",
                    "stop_contest",
                    &chan,
                    &contests,
                )
                .await;
            }
        }
        CallbackAction::Delete(_) => {
            let contests = contests::get_all(&ctx, chan.id);
            if contests.is_empty() {
                cb.answer(Some("You have no contests to delete!")).await;
            } else {
                cb.select_contest(
                    "Select the contest to delete",
                    "delete_contest",
                    &chan,
                    &contests,
                )
                .await;
            }
        }
        CallbackAction::Create(_) => create(&cb, &chan).await,
        CallbackAction::List(_) => list(&cb, &chan).await,
        CallbackAction::StartContest { contest, .. }
        | CallbackAction::StopContest { contest, .. }
        | CallbackAction::DeleteContest { contest, .. } => {
            let c = match contests::get(&ctx, contest) {
                Some(c) if c.chan == chan.id => c,
                _ => {
                    cb.answer(Some("This contest does not exist (anymore)."))
                        .await;
                    return;
                }
            };
            match action {
                CallbackAction::StartContest { .. } => start_contest(&cb, &chan, &c).await,
                CallbackAction::StopContest { .. } => stop_contest(&cb, &chan, &c).await,
                _ => delete_contest(&cb, &chan, &c).await,
            }
        }
        CallbackAction::Refuse | CallbackAction::Main(_) => unreachable!("handled above"),
    }
}

/// Returns the `ChatMember` of the `user_id` in the `chan`.
async fn chat_member(
    ctx: &Context,
    chan: i64,
    user_id: i64,
) -> telexide_fork::Result<telexide_fork::model::ChatMember> {
    ctx.api
        .get_chat_member(GetChatMember {
            chat_id: chan,
            user_id,
        })
        .await
}

/// The invited user (`cb.sender_id`) accepted the invitation of the `source` user.
async fn accept(cb: &Callback<'_>, chan: &Channel, source: i64, contest_id: i64) {
    let ctx = cb.ctx;
    let sender_id = cb.sender_id;
    let chan_link = markdown_link(&chan.name, &chan.link);

    let contest = match contests::get(ctx, contest_id) {
        Some(c) if c.chan == chan.id => c,
        _ => {
            cb.answer(Some("This contest does not exist (anymore)."))
                .await;
            return;
        }
    };
    if contest.started_at.is_none() || contest.stopped || Utc::now() > contest.end {
        cb.answer(Some("This contest is not active.")).await;
        return;
    }
    if source == sender_id {
        cb.answer(Some("You can't invite yourself!")).await;
        return;
    }

    // getChatMember always returns a ChatMember, even if the user never joined the chan.
    // if the request fails, the user does not exists and we should exit
    // if the request is ok, we need to check the type of the ChatMember
    match chat_member(ctx, chan.id, sender_id).await {
        Ok(m) if channels::is_member(&m) => {
            let text = format!("You are already a member of {chan_link}\\.");
            send_markdown(ctx, sender_id, &text, "already member").await;
            cb.answer(None).await;
            return;
        }
        Ok(_) => {}
        Err(err) => {
            error!("[accept] get_chat_member: {err}");
            send_text(ctx, sender_id, &err.to_string(), "already member").await;
            cb.answer(None).await;
            return;
        }
    }

    cb.answer(None).await;
    let text = format!("Please join \u{1f449} {chan_link} within the next 10 seconds\\.");
    send_markdown(ctx, sender_id, &text, "please join").await;

    sleep(Duration::from_secs(10)).await;

    let joined = match chat_member(ctx, chan.id, sender_id).await {
        Ok(m) => channels::is_member(&m),
        Err(err) => {
            error!("[accept] get_chat_member after join: {err}");
            false
        }
    };
    if joined {
        info!("Refer OK!");
        let res = store::insert_invitation(&db(ctx), source, sender_id, chan.id, contest.id);
        if let Err(err) = res {
            error!("[insert invitation] {err}");
            send_text(
                ctx,
                sender_id,
                "Failed to insert invitation: this invitation might already exist!",
                "failed to insert invitation",
            )
            .await;
        } else {
            let text = format!("You joined {chan_link} \u{1f917}");
            send_markdown(ctx, sender_id, &text, "joined send").await;
        }
    } else {
        info!("User not joined the channel after 10 seconds...");
        let text = escape_markdown("You haven't joined the channel within 10 seconds :(", None);
        send_markdown(ctx, sender_id, &text, "not join").await;
    }
    cb.delete_parent().await;
}

/// The owner wants to create a new contest for the `chan`.
async fn create(cb: &Callback<'_>, chan: &Channel) {
    let now: DateTime<Utc> = Utc::now();
    let text = escape_markdown(
        &format!(
            "Write a single message with every required info on a new line\n\n\
            Contest name\n\
            End date (YYYY-MM-DD hh:mm TZ)\n\
            Prize\n\n\
            For example a valid message is (note the GMT+1 timezone written as +01):\n\n\
            {month_string} {year}\n\
            {year}-{month}-28 20:00 +01\n\
            Amazon 50\u{20ac} Gift Card\n",
            year = now.format("%Y"),
            month = now.format("%m"),
            month_string = now.format("%B")
        ),
        None,
    );
    send_markdown(cb.ctx, cb.sender_id, &text, "create send").await;

    // adding chan to being_managed_channels since the raw
    // reply falls outiside this FSM
    if let Err(err) = store::set_managed_channel(&db(cb.ctx), chan.id) {
        error!("[insert being_managed_channels] {err}");
    }

    cb.answer(None).await;
    cb.delete_parent().await;
}

/// Shows the contests of the `chan`.
async fn list(cb: &Callback<'_>, chan: &Channel) {
    let ctx = cb.ctx;
    let contests = contests::get_all(ctx, chan.id);
    if contests.is_empty() {
        cb.answer(Some(
            "You don't have any active or past contests for this group/channel!",
        ))
        .await;
        return;
    }

    let mut table = Table::new("{:<} | {:<} | {:<} | {:<} | {:<} | {:<}");
    table.add_row(
        Row::new()
            .with_cell("Name")
            .with_cell("End")
            .with_cell("Prize")
            .with_cell("Started")
            .with_cell("Stopped")
            .with_cell("Users"),
    );
    for contest in &contests {
        table.add_row(
            Row::new()
                .with_cell(&contest.name)
                .with_cell(contest.end)
                .with_cell(&contest.prize)
                .with_cell(match contest.started_at {
                    Some(x) => format!("{x}"),
                    None => "No".to_string(),
                })
                .with_cell(if contest.stopped { "Yes" } else { "No" })
                .with_cell(contests::count_users(ctx, contest)),
        );
    }
    let text = format!(
        "```\n{}```\n\n{}",
        escape_markdown(&table.to_string(), Some("pre")),
        escape_markdown(
            "Dates are all converted to UTC timezone.\nBetter view on desktop.",
            None
        )
    );
    send_markdown(ctx, cb.sender_id, &text, "list contests").await;
    cb.answer(None).await;
    cb.back_to_manage_menu(chan).await;
}

/// Deletes the contest `c`.
async fn delete_contest(cb: &Callback<'_>, chan: &Channel, c: &Contest) {
    let text = match store::delete_contest(&db(cb.ctx), c.id) {
        Err(err) => {
            error!("[delete from contests] {err}");
            format!(
                "Error: {err}. You can't delete a contest with already some partecipant, this is unfair!"
            )
        }
        Ok(_) => "Done!".to_string(),
    };
    send_text(cb.ctx, cb.sender_id, &text, "send message delete contest").await;
    cb.answer(None).await;
    cb.back_to_manage_menu(chan).await;
}

/// Sends the markdown `text` to the `chan` and pins it. Errors are reported to the
/// `owner`.
async fn send_and_pin(ctx: &Context, chan: i64, owner: i64, text: &str) {
    let Some(message_id) = send_markdown(ctx, chan, text, "send to channel").await else {
        send_text(
            ctx,
            owner,
            "Unable to send the message to the group/channel.",
            "send to channel",
        )
        .await;
        return;
    };
    let res = ctx
        .api
        .pin_chat_message(PinChatMessage {
            chat_id: chan,
            message_id,
            disable_notification: false,
        })
        .await;
    if let Err(err) = res {
        error!("[pin message] {err}");
        send_text(ctx, owner, &err.to_string(), "pin message2").await;
    }
}

/// Starts the contest `c` and posts (and pins) the contest message in the `chan`.
async fn start_contest(cb: &Callback<'_>, chan: &Channel, c: &Contest) {
    let ctx = cb.ctx;
    let res = store::start_contest(&db(ctx), c.id, Utc::now());
    match res {
        Ok(Some(c)) => {
            send_text(ctx, cb.sender_id, "Contest started!", "send message").await;
            // Send message in the channel, indicating the contest name
            // the end date, the prize, and pin it on top until the end date comes
            // or the contest is stopped or deleted
            let link = bot_link(&bot_name(ctx), &join_param(c.id));
            let text = format!(
                "{title}\n\n{rules} *{prize}*\n{disclaimer}\n\n{bot_link}",
                title = escape_markdown(
                    &format!(
                        "\u{1f525}{name} contest \u{1f525}\nWho invites more friends wins a {prize}!",
                        prize = c.prize,
                        name = c.name
                    ),
                    None
                ),
                rules = escape_markdown(
                    &format!(
                        "1. Start the contest bot using the link below\n\
                        2. The bot gives you a link\n\
                        3. Share the link with your friends!\n\n\
                        At the end of the contest ({end_date}) the user that referred more friends \
                        will win a",
                        end_date = c.end
                    ),
                    None
                ),
                prize = escape_markdown(&c.prize, None),
                disclaimer = escape_markdown("You can check your rank with the /rank command", None),
                bot_link = escape_markdown(&link, None),
            );
            send_and_pin(ctx, c.chan, cb.sender_id, &text).await;
        }
        Ok(None) => {
            send_text(
                ctx,
                cb.sender_id,
                "You can't start an already started contest.",
                "send message",
            )
            .await;
        }
        Err(err) => {
            error!("[update/start contest] {err}");
            send_text(ctx, cb.sender_id, &err.to_string(), "send message").await;
        }
    }
    cb.answer(None).await;
    cb.back_to_manage_menu(chan).await;
}

/// Returns the message (not escaped) with the final ranking of the contest.
#[must_use]
pub fn ranking_message(c: &Contest, rank: &[crate::persistence::types::Rank]) -> String {
    let mut m = format!("\u{1f3c6} Contest ({}) finished \u{1f3c6}\n\n\n", c.name);
    for row in rank {
        let _ = writeln!(
            m,
            "{} {} - {}",
            rank_label(row.rank),
            display_name(&row.user),
            row.invites
        );
    }
    let _ = write!(
        m,
        "\n\nThe prize ({}) is being delivered to our champion \u{1f947}. Congratulations!!",
        c.prize
    );
    m
}

/// Stops the contest `c`, removes the users that left the channel, and announces the winner.
async fn stop_contest(cb: &Callback<'_>, chan: &Channel, c: &Contest) {
    let ctx = cb.ctx;
    let sender_id = cb.sender_id;
    if c.stopped {
        send_text(
            ctx,
            sender_id,
            "Contest already stopped. Doing nothing.",
            "stop send",
        )
        .await;
        cb.answer(None).await;
        cb.back_to_manage_menu(chan).await;
        return;
    }

    // Clean up ranks from users that joined and then left the channel
    contests::validate_users(ctx, c).await;

    // Stop contest on db
    let c = match store::stop_contest(&db(ctx), c.id) {
        Ok(Some(c)) => c,
        Ok(None) => {
            cb.answer(Some("Contest already stopped. Doing nothing."))
                .await;
            return;
        }
        Err(err) => {
            error!("[stop contest] {err}");
            send_text(ctx, sender_id, &err.to_string(), "stop send").await;
            cb.answer(None).await;
            return;
        }
    };

    // Create rank
    let rank = contests::ranking(ctx, &c);
    if rank.is_empty() {
        // No one partecipated in the challenge
        send_text(
            ctx,
            sender_id,
            "No one partecipated to the challenge. Doing nothing.",
            "stop send",
        )
        .await;
        cb.answer(None).await;
        cb.back_to_manage_menu(chan).await;
        return;
    }

    // Send the ranking to the channel and pin the message
    let text = escape_markdown(&ranking_message(&c, &rank), None);
    send_and_pin(ctx, c.chan, sender_id, &text).await;

    // Put into communication the bot user and the winner
    let winner = &rank[0].user;
    let text = if let Some(username) = &winner.username {
        format!("The winner username is @{username}. Get in touch and send the prize!")
    } else {
        "The winner has no username. It means you can communicate only through the bot.\n\n\
        Write NOW a message that will be delivered to the winner (if you can, just send the prize!).\n\n\
        NOTE: You can only send up to one message, hence a good idea is to share your username with the winner \
        in order to make they start a commucation with you in private."
            .to_string()
    };
    send_text(ctx, sender_id, &text, "stop send").await;
    if winner.username.is_none() {
        // Outside of FSM: the next message of the owner is delivered to the winner
        if let Err(err) = store::add_winner_to_contact(&db(ctx), winner.id, sender_id, c.id) {
            error!("[insert being_contacted_users] {err}");
        }
    }
    cb.answer(None).await;
}

/// Returns the ID of the channel from which the message has been forwarded, if any.
fn forwarded_from_channel(message: &Message) -> Option<i64> {
    message
        .forward_data
        .as_ref()
        .and_then(|forward_data| forward_data.from_chat.as_ref())
        .and_then(|from_chat| match from_chat {
            Chat::Channel(c) => Some(c.id),
            _ => None,
        })
}

/// Handles the commands (`/command@bot_name`) sent inside the groups.
async fn group_command(ctx: &Context, message: &Message, text: &str) {
    let bot_name = bot_name(ctx);
    let command = text
        .split_ascii_whitespace()
        .next()
        .unwrap_or_default()
        .to_string();
    if command == format!("/start@{bot_name}") {
        // NOTE: try_register checks that the user is an admin of the group
        if let Err(err) = start(ctx.clone(), message.clone()).await {
            error!("[inner start] {err:?}");
        }
        return;
    }
    let commands = ["help", "register", "contest", "list", "rank"];
    if commands
        .iter()
        .any(|c| command == format!("/{c}@{bot_name}"))
    {
        let text = format!(
            "All the commands, except for /start are disabled in groups. \
            /start is enabled only for the group admins.\n\nTo use them, start @{bot_name}"
        );
        send_text(
            ctx,
            message.chat.get_id(),
            &text,
            "disabled commands in groups",
        )
        .await;
    }
}

/// The owner sent a message: it can be the contest creation message, or the
/// message to deliver to the winner of a contest.
async fn owner_message(ctx: &Context, sender_id: i64, text: &str) {
    // Check if some of the user channel's are being managed
    // in that case it's plausible that the user is sending the message in this format
    // ```
    // contest name
    // end date (YYYY-MM-DD hh:mm TZ)
    // prize
    // ```
    if contests::lines(text).len() == 3 {
        let chan = store::managed_channel_of(&db(ctx), sender_id).unwrap_or_else(|err| {
            error!("[managed channel] {err}");
            None
        });
        if let Some(chan) = chan {
            let text = match contests::from_text(text, chan.id) {
                Ok(contest) => match store::insert_contest(&db(ctx), &contest) {
                    Ok(Some(_)) => {
                        // The creation is complete: the next messages are not about this
                        if let Err(err) = store::clear_managed_channels(&db(ctx), sender_id) {
                            error!("[clear managed channels] {err}");
                        }
                        format!("Contest {} created succesfully!", contest.name)
                    }
                    Ok(None) => format!(
                        "A contest named \"{}\" already exists in {}.\n\n\
                        Please send the message again with a different name.",
                        contest.name, chan.name
                    ),
                    Err(err) => {
                        error!("[insert contest] {err}");
                        "Something wrong happened while creating your new contest. \
                        Please try again later."
                            .to_string()
                    }
                },
                Err(err) => format!(
                    "Something wrong happened while creating your new contest.\n\n\
                    Error: {err}\n\n\
                    Please send a correct message"
                ),
            };
            send_text(ctx, sender_id, &text, "contest ok send").await;
            // NOTE: use sender_id because this must go on the private chat
            // user<->bot and not in the public chat.
            display_manage_menu(ctx, sender_id, &chan).await;
            return;
        }
    }

    // It can be a message being sent from an owner to a winner
    let winner = store::winner_to_contact(&db(ctx), sender_id).unwrap_or_else(|err| {
        error!("[winner to contact] {err}");
        None
    });
    if let Some((id, winner)) = winner {
        // NOTE: plain text, the owner message is not valid markdown
        if send_text(ctx, winner.id, text, "winner communication").await {
            send_text(
                ctx,
                sender_id,
                "Message delivered to the winner!",
                "winner postcom",
            )
            .await;
            if let Err(err) = store::mark_contacted(&db(ctx), id) {
                error!("[update being_contacted_users] {err}");
            }
        } else {
            send_text(
                ctx,
                sender_id,
                "Unable to deliver the message to the winner.",
                "winner postcom",
            )
            .await;
        }
        display_main_commands(ctx, sender_id).await;
    }
}

/// Callback function invoked every time an user send a text message to RaF.
/// It handles the behavior of the BoT in groups or when an owners is creating a context.
/// Also manages the final stage, when the owner is contacting a winner that has no username,
/// trough RaF.
///
/// # Arguments
/// * `ctx` - Telexide context
/// * `update` - The update message received
#[prepare_listener]
pub async fn message(ctx: Context, update: Update) {
    let UpdateContent::Message(ref message) = update.content else {
        return;
    };
    let Some(sender_id) = message.from.as_ref().map(|user| user.id) else {
        return;
    };
    let is_private = matches!(message.chat, Chat::Private(_));

    // If the user is forwarding a message from a channel (in the private chat with the bot),
    // we are in the registration flow.
    // NOTE: we can extract info from the source chat, only in case of channels.
    // For (super)groups we need to have the bot inside the (super)group and receive
    // a message.
    if is_private {
        if let Some(chat_id) = forwarded_from_channel(message) {
            info!("message handler: channel registration");
            if channels::try_register(&ctx, chat_id, sender_id).await {
                display_main_commands(&ctx, sender_id).await;
            }
            return;
        }
    }

    // If we are not in the channel registration flow, we just received a message
    // and we should check if the message is among the accepted ones.
    let Some(text) = message.get_text() else {
        return;
    };
    // We also receive commands in this handler, we need to skip them or correctly forward them
    // in case of commands that are used inside groups, e.g.
    // /start@bot_name
    if text.starts_with('/') {
        if !is_private {
            group_command(&ctx, message, &text).await;
        }
        return;
    }

    // From here below, we are interested only in messages sent from owners, in private
    if is_private && users::is_owner(&ctx, sender_id) {
        owner_message(&ctx, sender_id, &text).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::types::{Rank, User};

    #[test]
    fn parse_callbacks() {
        use CallbackAction::*;
        assert_eq!(
            CallbackAction::parse("\u{2705} 1 2 -100 4"),
            Some(Accept {
                source: 1,
                chan: -100,
                contest: 4
            })
        );
        assert_eq!(CallbackAction::parse("\u{274c}"), Some(Refuse));
        assert_eq!(CallbackAction::parse("manage -100"), Some(Manage(-100)));
        assert_eq!(CallbackAction::parse("main -100"), Some(Main(-100)));
        assert_eq!(CallbackAction::parse("create -100"), Some(Create(-100)));
        assert_eq!(CallbackAction::parse("delete -100"), Some(Delete(-100)));
        assert_eq!(CallbackAction::parse("start -100"), Some(Start(-100)));
        assert_eq!(CallbackAction::parse("stop -100"), Some(Stop(-100)));
        assert_eq!(CallbackAction::parse("list -100"), Some(List(-100)));
        assert_eq!(
            CallbackAction::parse("delete_contest -100 3"),
            Some(DeleteContest {
                chan: -100,
                contest: 3
            })
        );
        assert_eq!(
            CallbackAction::parse("start_contest -100 3"),
            Some(StartContest {
                chan: -100,
                contest: 3
            })
        );
        assert_eq!(
            CallbackAction::parse("stop_contest -100 3"),
            Some(StopContest {
                chan: -100,
                contest: 3
            })
        );
    }

    #[test]
    fn parse_invalid_callbacks() {
        for data in [
            "",
            "manage",
            "manage abc",
            "manage 1 2",
            "managed 1",
            "start_contest 1",
            "\u{2705} 1 2 3",
            "\u{274c} 1",
            "unknown 1",
        ] {
            assert_eq!(CallbackAction::parse(data), None, "{data}");
        }
    }

    #[test]
    fn ownership() {
        assert!(CallbackAction::Manage(1).requires_ownership());
        assert!(CallbackAction::StopContest {
            chan: 1,
            contest: 2
        }
        .requires_ownership());
        assert!(!CallbackAction::Accept {
            source: 1,
            chan: 2,
            contest: 3
        }
        .requires_ownership());
        assert!(!CallbackAction::Refuse.requires_ownership());
        assert_eq!(CallbackAction::Refuse.chan(), None);
        assert_eq!(CallbackAction::List(5).chan(), Some(5));
    }

    #[test]
    fn final_ranking_message() {
        let c = Contest {
            id: 1,
            name: "c".to_string(),
            prize: "p".to_string(),
            end: Utc::now(),
            started_at: None,
            stopped: true,
            chan: 1,
        };
        let user = |id: i64, username: Option<&str>| User {
            id,
            first_name: format!("u{id}"),
            last_name: None,
            username: username.map(ToString::to_string),
        };
        let rank = vec![
            Rank {
                rank: 1,
                invites: 3,
                user: user(1, Some("one")),
            },
            Rank {
                rank: 2,
                invites: 1,
                user: user(2, None),
            },
        ];
        let m = ranking_message(&c, &rank);
        assert!(m.contains("\u{1f947}#1! u1 (@one) - 3\n"));
        assert!(m.contains("\u{1f3c6} #2 u2 - 1\n"));
        assert!(m.contains("The prize (p)"));
    }
}
