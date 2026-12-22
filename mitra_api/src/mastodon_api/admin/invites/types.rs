use serde::{Deserialize, Serialize};

use mitra_models::accounts::types::{InviteCode as DbInviteCode};

#[derive(Serialize)]
pub struct InviteCode {
    code: String,
    note: Option<String>,
}

impl InviteCode {
    pub fn from_db(db_invite: DbInviteCode) -> Self {
        Self {
            code: db_invite.code,
            note: db_invite.note,
        }
    }
}

#[derive(Deserialize)]
pub struct InviteCodeForm {
    pub note: Option<String>,
}
