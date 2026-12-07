//! FIELD_REPORTS 2026-12-06 #27: v4s whose randomness the code relies on.

use uuid::Uuid;

/// 1. The id is the first half of the bearer token.
pub fn issue_refresh(random: &str) -> String {
    let token_id = Uuid::new_v4();
    let token = format!("{}.{}", token_id.simple(), random);
    token
}

pub struct PaymentIntent {
    pub id: String,
    pub client_secret: String,
}

/// 2. A stub intent's id builds its client secret.
pub fn create_payment_intent() -> PaymentIntent {
    let id = format!("pi_dev_{}", uuid::Uuid::new_v4().simple());
    PaymentIntent { client_secret: format!("{id}_secret_dev"), id }
}

pub struct Claims {
    pub sub: String,
    pub jti: String,
}

/// 3. The JWT ID claim is never stored.
pub fn issue(sub: String) -> Claims {
    Claims { sub, jti: Uuid::new_v4().to_string() }
}

/// 4. A 12-hex suffix: a v7's first 12 hex digits are its timestamp.
pub fn unique() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_string()
}

/// The control: a row id, still flagged.
pub fn create_order() -> String {
    let order_id = Uuid::new_v4();
    order_id.to_string()
}
