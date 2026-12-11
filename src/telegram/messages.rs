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

use log::error;
use std::string::ToString;
use telexide_fork::{
    api::types::{AnswerCallbackQuery, DeleteMessage, SendMessage},
    model::{InlineKeyboardButton, InlineKeyboardMarkup, ParseMode, ReplyMarkup},
    prelude::*,
};

use crate::persistence::types::Channel;

/// Sends to the `chat_id` the list of the commands.
/// Used to show a raw menu to the user after the execution of any command.
///
/// # Arguments
/// * `ctx` - Telexide context
/// * `chat_id` - The chat ID.
///
/// # Panics
/// Panics if Telegram returns a error.
pub async fn display_main_commands(ctx: &Context, chat_id: i64) {
    let text = escape_markdown(
        "What do you want to do?\n\
        /register - Register a channel/group to the bot\n\
        /list - List your registered groups/channels\n\
        /contest - Start/Manage the referral contest\n\
        /rank - Your rank in the challenges you joined\n",
        None,
    );
    let mut reply = SendMessage::new(chat_id, &text);
    reply.set_parse_mode(&ParseMode::MarkdownV2);
    let res = ctx.api.send_message(reply).await;
    if res.is_err() {
        let err = res.err().unwrap();
        error!("[help] {err}");
    }
}

/// Escape the input `text` to support Telegram Markdown V2.
/// Depending on the `entity_type` changes the rules. If in `pre`,`code` or `text_link`
/// there's only a small subset of characters to escape, otherwise the default pattern escapes
/// almost every non ASCII character.
///
/// # Arguments
/// * `text`: The string slice containing the text to escape
/// * `entity_type`: Optional entity type (`pre`, `code` or `text_link`).
///
/// # Panics
/// It panics if the regex used for the escape fails to be built.
#[must_use]
pub fn escape_markdown(text: &str, entity_type: Option<&str>) -> String {
    let mut pattern = r"\'_*[]()~`>#+-=|{}.!";
    if let Some(entity) = entity_type {
        pattern = match entity {
            "pre" | "code" => r"\`",
            "text_link" => r"\)",
            _ => pattern,
        };
    }
    let pattern = format!("([{}])", regex::escape(pattern));
    let re = regex::Regex::new(&pattern).unwrap();
    re.replace_all(text, r"\$1").to_string()
}

/// Deletes a message with `message_id` from `chat_id`.
///
/// # Arguments
/// * `ctx` - Telexide context
/// * `chat_id` - The chat ID.
/// * `message_id` - The ID of the message to delete.
///
/// # Panics
/// Panics if Telegram returns a error.
pub async fn delete_message(ctx: &Context, chat_id: i64, message_id: i64) {
    let res = ctx
        .api
        .delete_message(DeleteMessage::new(chat_id, message_id))
        .await;

    if res.is_err() {
        let err = res.err().unwrap();
        error!("[delete parent message] {err}");
    }
}

/// Display the manage menu (grid of buttons), to use when the user is
/// creating/managing contests.
///
/// # Arguments
/// * `ctx` - Telexide context
/// * `chat_id` - The chat ID.
/// * `chan` - The channel that's being managed.
///
/// # Panics
/// Panics if Telegram returns a error.
pub async fn display_manage_menu(ctx: &Context, chat_id: i64, chan: &Channel) {
    let mut reply = SendMessage::new(
        chat_id,
        &escape_markdown(&format!("{}\n\nWhat do you want to do?", chan.name), None),
    );
    reply.set_parse_mode(&ParseMode::MarkdownV2);
    let inline_keyboard = vec![
        vec![
            button("\u{270d}\u{fe0f} Create", &format!("create {}", chan.id)),
            button("\u{274c} Delete", &format!("delete {}", chan.id)),
        ],
        vec![
            button("\u{25b6}\u{fe0f} Start", &format!("start {}", chan.id)),
            button("\u{23f9} Stop", &format!("stop {}", chan.id)),
        ],
        vec![
            button("\u{1f4c4}List", &format!("list {}", chan.id)),
            button("\u{1f519}Menu", &format!("main {}", chan.id)),
        ],
    ];
    reply.set_parse_mode(&ParseMode::MarkdownV2);
    reply.set_reply_markup(&ReplyMarkup::InlineKeyboardMarkup(InlineKeyboardMarkup {
        inline_keyboard,
    }));

    let res = ctx.api.send_message(reply).await;
    if res.is_err() {
        let err = res.err().unwrap();
        error!("[manage send] {err}");
    }
}

/// Removes the loading icon added by telegram to the user-clicked button.
///
/// # Arguments
/// * `ctx` - Telexide contest
/// * `callback_id` - The ID that generated the loading icon to be added
/// * `text`  - Optional text to show, in an alert, if present.
///
/// # Panics
/// Panics of Telegram returns an error.
pub async fn remove_loading_icon(ctx: &Context, callback_id: &str, text: Option<&str>) {
    let res = ctx
        .api
        .answer_callback_query(AnswerCallbackQuery {
            callback_query_id: callback_id.to_string(),
            cache_time: None,
            show_alert: text.is_some(),
            text: text.map(ToString::to_string),
            url: None,
        })
        .await;
    if res.is_err() {
        error!("[remove_loading_icon] {}", res.err().unwrap());
    }
}

/// Creates an inline keyboard button that, once pressed, sends the `data` to the
/// callback handler.
#[must_use]
pub fn button(text: &str, data: &str) -> InlineKeyboardButton {
    InlineKeyboardButton {
        text: text.to_owned(),
        callback_data: Some(data.to_owned()),
        callback_game: None,
        login_url: None,
        pay: None,
        switch_inline_query: None,
        switch_inline_query_current_chat: None,
        url: None,
    }
}

/// Arranges the `buttons` in rows: two rows when there are more than 3 buttons,
/// one button per row otherwise.
#[must_use]
pub fn keyboard(buttons: &[InlineKeyboardButton]) -> InlineKeyboardMarkup {
    let partition_size = match buttons.len() / 2 {
        0 | 1 => 1,
        n => n,
    };
    InlineKeyboardMarkup {
        inline_keyboard: buttons
            .chunks(partition_size)
            .map(<[InlineKeyboardButton]>::to_vec)
            .collect(),
    }
}

/// Sends the plain `text` (no markdown) to the `chat_id`. Errors are logged, using `tag`.
///
/// Returns true on success.
pub async fn send_text(ctx: &Context, chat_id: i64, text: &str, tag: &str) -> bool {
    let res = ctx.api.send_message(SendMessage::new(chat_id, text)).await;
    if let Err(err) = res {
        error!("[{tag}] {err}");
        return false;
    }
    true
}

/// Sends the `text` to the `chat_id` using the `MarkdownV2` parse mode, hence
/// the `text` must be already escaped. Errors are logged, using `tag`.
///
/// Returns the sent message ID on success.
pub async fn send_markdown(ctx: &Context, chat_id: i64, text: &str, tag: &str) -> Option<i64> {
    let mut reply = SendMessage::new(chat_id, text);
    reply.set_parse_mode(&ParseMode::MarkdownV2);
    match ctx.api.send_message(reply).await {
        Ok(message) => Some(message.message_id),
        Err(err) => {
            error!("[{tag}] {err}");
            None
        }
    }
}

/// Returns the `MarkdownV2` link with the `text` (escaped) pointing to the `url` (escaped).
#[must_use]
pub fn markdown_link(text: &str, url: &str) -> String {
    format!(
        "[{}]({})",
        escape_markdown(text, None),
        escape_markdown(url, Some("text_link"))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape() {
        assert_eq!(escape_markdown("a.b!", None), "a\\.b\\!");
        assert_eq!(escape_markdown("1-2 (3)", None), "1\\-2 \\(3\\)");
        assert_eq!(escape_markdown("a\\b", None), "a\\\\b");
        assert_eq!(escape_markdown("a`b.", Some("code")), "a\\`b.");
        assert_eq!(
            escape_markdown("https://x.y/a)b", Some("text_link")),
            "https://x.y/a\\)b"
        );
    }

    #[test]
    fn link() {
        assert_eq!(
            markdown_link("my.chan", "https://t.me/+a)b"),
            "[my\\.chan](https://t.me/+a\\)b)"
        );
    }

    #[test]
    fn keyboard_layout() {
        let buttons = |n: usize| -> Vec<InlineKeyboardButton> {
            (0..n).map(|i| button(&i.to_string(), "x")).collect()
        };
        let rows = |n: usize| -> Vec<usize> {
            keyboard(&buttons(n))
                .inline_keyboard
                .iter()
                .map(Vec::len)
                .collect()
        };
        assert_eq!(rows(1), vec![1]);
        assert_eq!(rows(3), vec![1, 1, 1]);
        assert_eq!(rows(4), vec![2, 2]);
        assert_eq!(rows(7), vec![3, 3, 1]);
        assert!(keyboard(&[]).inline_keyboard.is_empty());
    }
}
