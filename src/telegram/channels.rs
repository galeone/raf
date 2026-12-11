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

use log::{error, info};
use telexide_fork::{
    api::types::{CreateChatInviteLink, GetChat, GetChatAdministrators, GetChatMember},
    model::{AdministratorMemberStatus, Chat, ChatMember},
    prelude::*,
};

use crate::persistence::{store, types::Channel};
use crate::telegram::{db, messages::send_text};

/// Returns all the channels owned by `user_id`.
///
/// # Arguments:
/// * `ctx` - Telexide `Context`
/// * `user_id` - The user ID
#[must_use]
pub fn get_all(ctx: &Context, user_id: i64) -> Vec<Channel> {
    store::channels_of(&db(ctx), user_id).unwrap_or_else(|err| {
        error!("[channels::get_all] {err}");
        vec![]
    })
}

/// Returns the channel with the specified `id`, if registered.
///
/// # Arguments:
/// * `ctx` - Telexide `Context`
/// * `id` - The channel ID
#[must_use]
pub fn get(ctx: &Context, id: i64) -> Option<Channel> {
    store::channel(&db(ctx), id).unwrap_or_else(|err| {
        error!("[channels::get] {err}");
        None
    })
}

/// Returns true if the `member` is (still) inside the chat.
#[must_use]
pub fn is_member(member: &ChatMember) -> bool {
    match member {
        ChatMember::Administrator(_) | ChatMember::Creator(_) | ChatMember::Member(_) => true,
        ChatMember::Restricted(r) => r.is_member,
        ChatMember::Kicked(_) | ChatMember::Left(_) => false,
    }
}

/// Returns true if the `member` is an administrator (or the creator) of the chat.
#[must_use]
pub fn is_admin(member: &ChatMember) -> bool {
    matches!(
        member,
        ChatMember::Administrator(_) | ChatMember::Creator(_)
    )
}

/// Returns all the admins of the `chat_id`. In case of errors sends a message to the `user_id`
/// and logs with `error!`.
///
/// # Arguments
/// * `ctx` - Telexide context
/// * `chat_id` - The unique id of the group/chan under examination
/// * `user_id` - The user that requested this admin list.
pub async fn admins(ctx: &Context, chat_id: i64, user_id: i64) -> Vec<AdministratorMemberStatus> {
    let admins = ctx
        .api
        .get_chat_administrators(GetChatAdministrators { chat_id })
        .await;
    match admins {
        Err(err) => {
            error!("[admins] get_chat_administrators of {chat_id}: {err}");
            send_text(
                ctx,
                user_id,
                "Error! You must add this bot as admin of the group/channel.",
                "admins",
            )
            .await;
            vec![]
        }
        Ok(admins) => admins
            .into_iter()
            .filter_map(|u| {
                if let ChatMember::Administrator(admin) = u {
                    Some(admin)
                } else {
                    None
                }
            })
            .collect(),
    }
}

/// Returns true if the `admin` is the bot (`bot_id`), with the permissions required by `RaF`.
fn bot_has_permissions(admin: &AdministratorMemberStatus, bot_id: i64, is_channel: bool) -> bool {
    // permissions in channel and groups are a bit different
    admin.user.is_bot
        && admin.user.id == bot_id
        && admin.can_manage_chat
        && if is_channel {
            admin.can_post_messages.unwrap_or(false)
        } else {
            admin.can_pin_messages.unwrap_or(false)
        }
}

/// Returns true if the bot is an admin of the chat, with the permissions required by `RaF`.
async fn bot_can_manage(ctx: &Context, chat_id: i64, registered_by: i64, is_channel: bool) -> bool {
    let me = match ctx.api.get_me().await {
        Ok(me) => me,
        Err(err) => {
            error!("[register] get_me {err}");
            return false;
        }
    };
    admins(ctx, chat_id, registered_by)
        .await
        .iter()
        .any(|admin| bot_has_permissions(admin, me.id, is_channel))
}

/// Returns the link to the chat: the invite link if present, the public link
/// (`username`) otherwise. If none of them is present, tries to create an invite link.
async fn chat_link(
    ctx: &Context,
    chat_id: i64,
    invite_link: Option<String>,
    username: Option<String>,
) -> Option<String> {
    match (invite_link, username) {
        (Some(invite_link), _) => Some(invite_link),
        (None, Some(username)) => Some(format!("https://t.me/{username}")),
        (None, None) => ctx
            .api
            .create_chat_invite_link(CreateChatInviteLink {
                chat_id,
                expire_date: None,
                member_limit: None,
            })
            .await
            .map(|invite| invite.invite_link)
            .map_err(|err| error!("[register] create_chat_invite_link {chat_id}: {err}"))
            .ok(),
    }
}

/// Tries to register a chat identified by its `chat_id`. The chat can be
/// - a channel
/// - a group
/// - a supergroup
///
/// The user that's registering the chat must be an admin (or the creator) of the chat.
///
/// Returns true in case of registration success.
///
/// # Arguments
/// * `ctx` - Telexide context
/// * `chat_id` - Unique identifier of the chat
/// * `registered_by` - Unique identifier of the `User` (`user.id`) that wants to register the
///   chat.
pub async fn try_register(ctx: &Context, chat_id: i64, registered_by: i64) -> bool {
    // NOTE: we need this get_chat call because chat.invite_link is returned only by
    // calling GetChat: https://core.telegram.org/bots/api#chat
    info!("try_register begin");
    let chat = match ctx.api.get_chat(GetChat { chat_id }).await {
        Ok(chat) => chat,
        Err(err) => {
            error!("[register] get_chat {chat_id}: {err}");
            send_text(
                ctx,
                registered_by,
                "Unable to get the group/channel info: the bot must be admin of the channel/group.",
                "register",
            )
            .await;
            return false;
        }
    };
    let (invite_link, username, title, is_channel) = match chat {
        Chat::Channel(c) => (c.invite_link, c.username, c.title, true),
        Chat::Group(c) => (c.invite_link, c.username, c.title, false),
        Chat::SuperGroup(c) => (c.invite_link, c.username, c.title, false),
        Chat::Private(_) => {
            // INFO: there's no need to send anything back to the user: this is not a
            // chan/group/supergroup
            info!("[register] {chat_id} is a private chat");
            return false;
        }
    };

    let Some(link) = chat_link(ctx, chat_id, invite_link, username).await else {
        info!("[register] Unable to extract invite link / username for {chat_id}");
        send_text(
            ctx,
            registered_by,
            "Unable to get (or create) an invite link for the group/channel.",
            "register",
        )
        .await;
        return false;
    };

    // Only the admins of the chat can register it
    let user_is_admin = matches!(
        ctx.api
            .get_chat_member(GetChatMember {
                chat_id,
                user_id: registered_by,
            })
            .await,
        Ok(ref member) if is_admin(member)
    );
    if !user_is_admin {
        info!("[register] user {registered_by} is not an admin of {chat_id}");
        send_text(
            ctx,
            registered_by,
            "Only the admins of the channel/group can register it.",
            "register",
        )
        .await;
        return false;
    }

    let found = bot_can_manage(ctx, chat_id, registered_by, is_channel).await;

    if !found {
        send_text(
            ctx,
            registered_by,
            "The bot must be admin of the channel/group, and shall be able to:\n\n\
            1. manage the chat.\n2. post messages\n3. pin messages",
            "register",
        )
        .await;
        return false;
    }

    let res = store::register_channel(
        &db(ctx),
        &Channel {
            id: chat_id,
            registered_by,
            link,
            name: title.clone(),
        },
    );

    let (registered, text) = match res {
        Err(err) => {
            error!("[register] {err}");
            (false, format!("Error while registering {title}: {err}"))
        }
        Ok(false) => (
            false,
            format!("Channel/Group {title} is already registered by another user."),
        ),
        Ok(true) => (
            true,
            format!("Channel/Group {title} registered succesfully!"),
        ),
    };
    send_text(ctx, registered_by, &text, "final register").await;
    info!("try_register end");
    registered
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(json: &str) -> ChatMember {
        serde_json::from_str(json).unwrap()
    }

    const USER: &str = r#"{"id": 1, "is_bot": false, "first_name": "a"}"#;

    #[test]
    fn membership() {
        let m = member(&format!(r#"{{"status": "member", "user": {USER}}}"#));
        assert!(is_member(&m));
        assert!(!is_admin(&m));

        let m = member(&format!(r#"{{"status": "left", "user": {USER}}}"#));
        assert!(!is_member(&m));

        let m = member(&format!(
            r#"{{"status": "kicked", "user": {USER}, "until_date": 0}}"#
        ));
        assert!(!is_member(&m));

        let m = member(&format!(
            r#"{{"status": "creator", "user": {USER}, "is_anonymous": false}}"#
        ));
        assert!(is_member(&m));
        assert!(is_admin(&m));
    }
}
