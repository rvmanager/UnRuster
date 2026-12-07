//! FIELD_REPORTS 2026-12-06 #14 and #19.

pub struct Channel;

pub struct AuthenticatedClient {
    global_channel: Channel,
    shard_channel: Channel,
}

impl AuthenticatedClient {
    pub fn channel(&self) -> Channel {
        self.shard_channel.clone()
    }

    pub fn global_channel(&self) -> Channel {
        self.global_channel.clone()
    }
}

pub struct InternalClient {
    channel: Channel,
}

impl InternalClient {
    pub fn channel(&self) -> Channel {
        self.channel.clone()
    }
}

pub struct Answer(Vec<u8>);

impl Answer {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = self.0.clone();
        out.push(0);
        out
    }
}

pub struct Ticket(u64);

impl Ticket {
    pub fn to_bytes(&self) -> Vec<u8> {
        self.0.to_be_bytes().to_vec()
    }
}

/// Four integers in a browser view model…
pub struct DashboardStats {
    pub active_offers: i32,
    pub pending_claims: i32,
    pub total_claims_fulfilled: i32,
    pub total_points_redeemed: i64,
}

/// …and four in a config section.
pub struct LearningSection {
    pub max_sessions: i32,
    pub min_questions: i32,
    pub streak_days: i32,
    pub cooldown_ms: i64,
}

/// #24: a name that spells `id` twice is one member, not two.
pub struct Users;

impl Users {
    pub fn internal_id_by_public_id(&self, id: &u128) -> Option<u128> {
        Some(*id)
    }
}

pub struct Attempts;

impl Attempts {
    pub fn attempt_session_id(&self, id: &u128) -> Option<u128> {
        Some(id + 1)
    }
}
