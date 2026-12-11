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
use telexide_fork::prelude::*;

use crate::persistence::{store, types::User};
use crate::telegram::db;

/// Returns the `User` with the specified `id`, if any.
///
/// # Arguments
/// * `ctx` - Telexide context
/// * `id` - The user ud
#[must_use]
pub fn get(ctx: &Context, id: i64) -> Option<User> {
    store::user(&db(ctx), id).unwrap_or_else(|err| {
        error!("[users::get] {err}");
        None
    })
}

/// Returns the complete list of owners. Owners are the users who registered a channel/group.
///
/// # Arguments
/// * `ctx` - Telexide context
#[must_use]
pub fn owners(ctx: &Context) -> Vec<User> {
    store::owners(&db(ctx)).unwrap_or_else(|err| {
        error!("[users::owners] {err}");
        vec![]
    })
}

/// Returns true if the user registered at least a channel/group.
///
/// # Arguments
/// * `ctx` - Telexide context
/// * `id` - The user id
#[must_use]
pub fn is_owner(ctx: &Context, id: i64) -> bool {
    store::is_owner(&db(ctx), id).unwrap_or_else(|err| {
        error!("[users::is_owner] {err}");
        false
    })
}
