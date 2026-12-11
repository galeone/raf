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

use log::{error, info, warn};
use std::fmt::Write;
use std::sync::atomic::Ordering;
use tokio::time::{sleep, Duration};

use telexide_fork::{
    api::types::SendMessage,
    framework::{CommandError, CommandResult},
    model::{Chat, ParseMode, ReplyMarkup},
    prelude::*,
};

use crate::{
    persistence::{
        store,
        types::{Audience, BroadcastKey, User},
    },
    telegram::{
        bot_name, channels, contests, db,
        links::{self, bot_link, invite_param},
        messages::{
            button, display_main_commands, escape_markdown, keyboard, markdown_link, send_markdown,
            send_text,
        },
        users,
    },
};

/// Returns the full name of the user, followed by the @username if present.
#[must_use]
pub fn display_name(user: &User) -> String {
    let mut name = user.first_name.clone();
    if let Some(last_name) = &user.last_name {
        name.push(' ');
        name.push_str(last_name);
    }
    if let Some(username) = &user.username {
        let _ = write!(name, " (@{username})");
    }
    name
}

/// Returns the medal/rank string for the `rank` position.
#[must_use]
pub fn rank_label(rank: i64) -> String {
    match rank {
        1 => "\u{1f947}#1!".to_string(),
        2 | 3 => format!("\u{1f3c6} #{rank}"),
        _ => format!("#{rank}"),
    }
}

/// Returns the sender of the message, if any, logging its absence.
fn sender(message: &Message) -> Result<i64, CommandError> {
    message
        .from
        .as_ref()
        .map(|user| user.id)
        .ok_or_else(|| CommandError("message without sender".to_owned()))
}

/// Rank command. Shows to the user his/her rank for every joined challenge.
///
/// # Arguments
/// * `ctx` - Telexide context
/// * `message` - Received message with the command inside
#[command(description = "Your rank in the challenges you joined")]
pub async fn rank(ctx: Context, message: Message) -> CommandResult {
    info!("rank command begin");
    let sender_id = sender(&message)?;
    let ranks = store::user_ranks(&db(&ctx), sender_id).unwrap_or_else(|err| {
        error!("[rank] {err}");
        vec![]
    });

    let text = if ranks.is_empty() {
        "You haven't invited anyone in any contest yet!".to_string()
    } else {
        let mut m = "Your rankings\n\n".to_string();
        for rank_contest in ranks {
            let c = rank_contest.c;
            let _ = writeln!(
                m,
                "Contest \"{}\" ({}): {} ({} invites)",
                c.name,
                c.end,
                rank_label(rank_contest.rank),
                rank_contest.invites
            );
        }
        m
    };
    send_markdown(&ctx, sender_id, &escape_markdown(&text, None), "rank").await;
    display_main_commands(&ctx, sender_id).await;
    info!("rank command end");
    Ok(())
}

/// Help command. Shows to the user the help menu with the complete command list.
///
/// # Arguments
/// * `ctx` - Telexide context
/// * `message` - Received message with the command inside
#[command(description = "Help menu")]
pub async fn help(ctx: Context, message: Message) -> CommandResult {
    info!("help command begin");
    let sender_id = sender(&message)?;
    let text = escape_markdown(
        "I can create contests based on the referral strategy. \
        The user that referes more (legit) users will win a prize!\n\n\
        You can control me by sending these commands:\n\n\
        /register - Register a channel/group to the bot\n\
        /list - List your registered groups/channels\n\
        /contest - Start/Manage the referral contest\n\
        /rank - Your rank in the challenges you joined\n\
        /help - This menu",
        None,
    );
    send_markdown(&ctx, sender_id, &text, "help").await;
    info!("help command end");
    Ok(())
}

/// Contest command. Start/Manage the referral contest.
///
/// # Arguments
/// * `ctx` - Telexide context
/// * `message` - Received message with the commands inside
#[command(description = "Start/Manage the referral contest")]
pub async fn contest(ctx: Context, message: Message) -> CommandResult {
    info!("contest command begin");
    let sender_id = sender(&message)?;
    let channels = channels::get_all(&ctx, sender_id);

    if channels.is_empty() {
        send_text(
            &ctx,
            sender_id,
            "You have no registered groups/channels!",
            "list channels",
        )
        .await;
        display_main_commands(&ctx, sender_id).await;
    } else {
        let mut reply = SendMessage::new(sender_id, "Select the group/channel you want to manage");
        let buttons: Vec<_> = channels
            .iter()
            .map(|channel| button(&channel.name, &format!("manage {}", channel.id)))
            .collect();
        reply.set_reply_markup(&ReplyMarkup::InlineKeyboardMarkup(keyboard(&buttons)));
        if let Err(err) = ctx.api.send_message(reply).await {
            error!("[list channels] {err}");
        }
    }

    info!("contest command end");
    Ok(())
}

/// Sends to the `sender_id` the invitation link to share, for the `contest`.
async fn send_invite_link(
    ctx: &Context,
    sender_id: i64,
    contest: &crate::persistence::types::Contest,
    chan: &crate::persistence::types::Channel,
) -> CommandResult {
    let invite_link = bot_link(&bot_name(ctx), &invite_param(contest.id, sender_id));
    let text = escape_markdown(
        &format!(
            "Thank you for joining the {contest_name} contest!\n\
            Here's the link to use for inviting your friends to join {chan_name}:\n\n\
            \u{1f449}\u{1f3fb}{invite_link}",
            contest_name = contest.name,
            chan_name = chan.name,
        ),
        None,
    );
    let mut reply = SendMessage::new(sender_id, &text);
    reply.set_parse_mode(&ParseMode::MarkdownV2);
    ctx.api.send_message(reply).await?;
    Ok(())
}

/// Handles the `/start <param>` command, where param is a `RaF` generated deep link.
async fn start_with_param(ctx: &Context, message: &Message, param: &str) -> CommandResult {
    let sender_id = sender(message)?;
    let fail = |text: &'static str| async move {
        send_text(ctx, sender_id, text, "start").await;
        Err(CommandError(text.to_owned()))
    };

    let Some(params) = links::decode(param) else {
        return fail("Invalid link. Contact the support.").await;
    };
    info!("start params decoded: {params:?}");

    let contest = match contests::get(ctx, params.contest) {
        Some(c) if params.chan.is_none_or(|chan| chan == c.chan) => c,
        _ => return fail("This contest does not exist (anymore).").await,
    };
    let Some(chan) = channels::get(ctx, contest.chan) else {
        return fail("The group/channel of this contest does not exist (anymore).").await;
    };
    if contest.started_at.is_none() || contest.stopped || contest.end < chrono::Utc::now() {
        return fail("This contest is not active.").await;
    }

    match params.source {
        // Invitation from another user
        Some(source) if source != sender_id => {
            let Some(user) = users::get(ctx, source) else {
                return fail(
                    "Something wrong with the user that's inviting you.\nContact the support.",
                )
                .await;
            };

            let mut reply = SendMessage::new(
                sender_id,
                &escape_markdown(
                    &format!("{} invited you to join {}", display_name(&user), chan.name),
                    None,
                ),
            );
            // tick, source, dest, chan, contest
            let accept = format!(
                "\u{2705} {} {} {} {}",
                user.id, sender_id, chan.id, contest.id
            );
            reply.set_parse_mode(&ParseMode::MarkdownV2);
            reply.set_reply_markup(&ReplyMarkup::InlineKeyboardMarkup(
                telexide_fork::model::InlineKeyboardMarkup {
                    inline_keyboard: vec![vec![
                        button("Accept \u{2705}", &accept),
                        button("Refuse \u{274c}", "\u{274c}"),
                    ]],
                },
            ));
            ctx.api.send_message(reply).await?;
            Ok(())
        }
        // Bot generated url (or the user clicked its own link):
        // generate invite url for current user
        _ => send_invite_link(ctx, sender_id, &contest, &chan).await,
    }
}

/// Start command. Depending on the `message` content executes different actions.
/// In any case, it adds the users to the list of the known users.
///
/// - If the message contains only `/start` it starts the bot with an hello message, or
/// it registers the group if sent inside a group.
/// - If the message contains the base64 encoded parameters: contest, source
/// this is an invitation link from user, to join the channel, because of contest.
/// - If the message contains the base64 encoded parameter: contest
/// this is the link `RaF` generated and posted to the channel, that ever partecipant uses to
/// generate its own referral link.
///
/// # Arguments
/// * `ctx` - Telexide context
/// * `message` - Received message with the commands inside
#[command(description = "Start the Bot")]
pub async fn start(ctx: Context, message: Message) -> CommandResult {
    info!("start command begin");
    let user = message
        .from
        .clone()
        .ok_or_else(|| CommandError("message without sender".to_owned()))?;
    let sender_id = user.id;

    // On start, save (or update) the user
    let res = store::upsert_user(
        &db(&ctx),
        &User {
            id: user.id,
            first_name: user.first_name,
            last_name: user.last_name,
            username: user.username,
        },
    );
    if let Err(err) = res {
        error!("[insert user] {err}");
        send_text(
            &ctx,
            sender_id,
            &format!("[insert user] {err}"),
            "insert user",
        )
        .await;
    }

    let text = message.get_text().unwrap_or_default();
    let mut split = text.split_ascii_whitespace();
    split.next(); // /start
    if let Some(param) = split.next() {
        start_with_param(&ctx, &message, param).await?;
    } else if let Chat::Private(_) = message.chat {
        send_text(
            &ctx,
            sender_id,
            "Welcome to RaF (Refer a Friend) Bot! Have a look at the command list, with /help",
            "start",
        )
        .await;
    } else {
        // This is a start from a group/supergroup: register the group as a channel.
        let chat_id = message.chat.get_id();
        if channels::try_register(&ctx, chat_id, sender_id).await {
            display_main_commands(&ctx, sender_id).await;
        }
    }

    info!("start command end");
    Ok(())
}

/// Register command. Shows to the user the procedure to register a channel/group to `RaF`.
///
/// # Arguments
/// * `ctx` - Telexide context
/// * `message` - Received message with the commands inside
#[command(description = "Register your group/channel to the bot")]
pub async fn register(ctx: Context, message: Message) -> CommandResult {
    info!("register command begin");
    let sender_id = sender(&message)?;
    ctx.api
        .send_message(SendMessage::new(
            sender_id,
            "To register a channel to RaF\n\n\
            1) Add the bot as admin in your channel\n\
            2) Forward a message from your channel to complete the registartion\n\n\
            To register a group/supergroup to RaF:\n\n\
            1) Add the bot as admin in your group/supergroup\n\
            2) Start the bot inside the group/supergroup\n\n\
            That's it.",
        ))
        .await?;
    display_main_commands(&ctx, sender_id).await;
    info!("register command end");
    Ok(())
}

/// List command. Shows to the user the channels/groups registered
///
/// # Arguments
/// * `ctx` - Telexide context
/// * `message` - Received message with the commands inside
#[command(description = "List your registered channels/groups")]
pub async fn list(ctx: Context, message: Message) -> CommandResult {
    info!("list command begin");
    let sender_id = sender(&message)?;
    let channels = channels::get_all(&ctx, sender_id);
    let text = if channels.is_empty() {
        escape_markdown("You don't have any channel registered, yet!", None)
    } else {
        channels
            .iter()
            .enumerate()
            .fold(String::new(), |mut text, (i, chan)| {
                let _ = writeln!(
                    text,
                    "{} {}",
                    escape_markdown(&format!("{}.", i + 1), None),
                    markdown_link(&chan.name, &chan.link)
                );
                text
            })
    };
    send_markdown(&ctx, sender_id, &text, "list channels").await;
    display_main_commands(&ctx, sender_id).await;

    info!("list command exit");
    Ok(())
}

/// What the `/broadcast` command asks to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BroadcastRequest {
    /// The secret code is missing or wrong: the command is ignored.
    Unauthorized,
    /// Send the message only to the sender, together with the recipients count.
    Preview,
    /// Send the message to the audience.
    Send(Audience),
    /// The requested audience does not exist.
    InvalidAudience(String),
}

/// Parses the `/broadcast <code> [all|owners|creators]` command text.
#[must_use]
pub fn parse_broadcast(text: &str, code: &str) -> BroadcastRequest {
    let mut tokens = text.split_ascii_whitespace().skip(1); // skip /broadcast
    if tokens.next() != Some(code) {
        return BroadcastRequest::Unauthorized;
    }
    match tokens.next() {
        None => BroadcastRequest::Preview,
        Some(audience) => audience
            .parse()
            .map_or_else(BroadcastRequest::InvalidAudience, BroadcastRequest::Send),
    }
}

/// Delay between two broadcast messages, to stay below the Telegram rate limits.
const BROADCAST_DELAY: Duration = Duration::from_millis(50);

/// Broadcast command. Available only when the bot is started with the broadcast flag.
/// Sends the content of the `broadcast.md` file (`MarkdownV2`) to the chosen audience.
///
/// Usage: `/broadcast <code> [all|owners|creators]` where `code` is the secret printed
/// in the logs at startup.
/// - Without the audience, the message is sent only to the sender (preview), together with
///   the number of recipients of every audience.
/// - `all`: every user and channel.
/// - `owners`: the users that registered at least a channel/group.
/// - `creators`: the users that created at least a contest.
///
/// The message can be broadcasted only once per run.
///
/// # Arguments
/// * `ctx` - Telexide context
/// * `message` - Received message with the command inside
#[command(description = "Broadcast a message to users and/or channels")]
pub async fn broadcast(ctx: Context, message: Message) -> CommandResult {
    info!("broadcast command begin");
    let sender_id = sender(&message)?;
    let config = {
        let guard = ctx.data.read();
        guard.get::<BroadcastKey>().cloned()
    }
    .ok_or_else(|| CommandError("broadcast mode not configured".to_owned()))?;

    let audience = match parse_broadcast(&message.get_text().unwrap_or_default(), &config.code) {
        BroadcastRequest::Unauthorized => {
            warn!("[broadcast] ignoring unauthorized request from {sender_id}");
            return Ok(());
        }
        BroadcastRequest::InvalidAudience(audience) => {
            let text = format!("Unknown audience {audience}. Use one of: all, owners, creators.");
            send_text(&ctx, sender_id, &text, "broadcast").await;
            return Ok(());
        }
        BroadcastRequest::Preview => None,
        BroadcastRequest::Send(audience) => Some(audience),
    };

    let text = std::fs::read_to_string("broadcast.md")
        .map_err(|err| CommandError(format!("unable to read broadcast.md: {err}")))?;

    let Some(audience) = audience else {
        // Preview: the message to the sender, and the recipients count
        if send_markdown(&ctx, sender_id, &text, "broadcast preview")
            .await
            .is_none()
        {
            send_text(
                &ctx,
                sender_id,
                "Unable to send broadcast.md: check the MarkdownV2 syntax (see the logs).",
                "broadcast preview",
            )
            .await;
            return Ok(());
        }
        let mut summary = "Preview sent. Recipients:\n".to_string();
        for audience in Audience::ALL {
            let count = store::broadcast_recipients(&db(&ctx), audience)
                .map_or(-1, |ids| i64::try_from(ids.len()).unwrap_or(i64::MAX));
            let _ = writeln!(summary, "- {}: {count}", audience.name());
        }
        let _ = write!(
            summary,
            "\nTo send it: /broadcast {} <all|owners|creators>",
            config.code
        );
        send_text(&ctx, sender_id, &summary, "broadcast preview").await;
        return Ok(());
    };

    if config.sent.swap(true, Ordering::SeqCst) {
        send_text(
            &ctx,
            sender_id,
            "The message has already been broadcasted. Restart the bot to send another one.",
            "broadcast",
        )
        .await;
        return Ok(());
    }

    let recipients = store::broadcast_recipients(&db(&ctx), audience)
        .map_err(|err| CommandError(format!("unable to get the recipients: {err}")))?;
    info!(
        "sending broadcast to {} recipients ({})",
        recipients.len(),
        audience.name()
    );

    let (mut sent, mut failed) = (0, 0);
    for id in &recipients {
        if send_markdown(&ctx, *id, &text, &format!("broadcast to {id}"))
            .await
            .is_some()
        {
            sent += 1;
        } else {
            failed += 1;
        }
        sleep(BROADCAST_DELAY).await;
    }

    let summary = format!(
        "Broadcast to {} completed: {sent} delivered, {failed} failed (blocked the bot, \
        deleted accounts, ...).",
        audience.name()
    );
    info!("{summary}");
    send_text(&ctx, sender_id, &summary, "broadcast").await;
    info!("broadcast command end");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        let mut u = User {
            id: 1,
            first_name: "A".to_string(),
            last_name: None,
            username: None,
        };
        assert_eq!(display_name(&u), "A");
        u.last_name = Some("B".to_string());
        u.username = Some("ab".to_string());
        assert_eq!(display_name(&u), "A B (@ab)");
    }

    #[test]
    fn broadcast_requests() {
        let code = "s3cr3t";
        assert_eq!(
            parse_broadcast("/broadcast", code),
            BroadcastRequest::Unauthorized
        );
        assert_eq!(
            parse_broadcast("/broadcast wrong owners", code),
            BroadcastRequest::Unauthorized
        );
        assert_eq!(
            parse_broadcast("/broadcast owners", code),
            BroadcastRequest::Unauthorized
        );
        assert_eq!(
            parse_broadcast("/broadcast s3cr3t", code),
            BroadcastRequest::Preview
        );
        assert_eq!(
            parse_broadcast("/broadcast s3cr3t owners", code),
            BroadcastRequest::Send(Audience::Owners)
        );
        assert_eq!(
            parse_broadcast("/broadcast@raf_bot s3cr3t creators", code),
            BroadcastRequest::Send(Audience::ContestCreators)
        );
        assert_eq!(
            parse_broadcast("/broadcast s3cr3t all", code),
            BroadcastRequest::Send(Audience::All)
        );
        assert_eq!(
            parse_broadcast("/broadcast s3cr3t everyone", code),
            BroadcastRequest::InvalidAudience("unknown audience: everyone".to_string())
        );
    }

    #[test]
    fn ranks() {
        assert_eq!(rank_label(1), "\u{1f947}#1!");
        assert_eq!(rank_label(3), "\u{1f3c6} #3");
        assert_eq!(rank_label(4), "#4");
    }
}
