//! `uuid-not-v7` fixture. Every line ending `// FLAG` must be reported, and
//! nothing else.
use uuid::Uuid;

pub struct User {
    pub id: Uuid,
    pub session_token: Uuid,
}

pub struct SessionToken(Uuid);

impl SessionToken {
    pub fn new(v: Uuid) -> Self {
        SessionToken(v)
    }
}

pub fn create_user() -> User {
    User {
        id: Uuid::new_v4(), // FLAG
        session_token: Uuid::new_v4(),
    }
}

pub fn insert_order(db: &Db) {
    let order_id = Uuid::new_v4(); // FLAG
    db.query("INSERT INTO orders (id) VALUES ($1)").bind(order_id);
    let api_key_id = Uuid::new_v4(); // FLAG
    let api_key = Uuid::new_v4();
    let nonce = Uuid::new_v4();
    let legacy = uuid::Uuid::now_v1(&[1, 2, 3, 4, 5, 6]); // FLAG
    let fresh = Uuid::now_v7();
    let named = Uuid::new_v5(&Uuid::NAMESPACE_URL, b"x");
    let wrapped = SessionToken::new(Uuid::new_v4());
    let id = maybe().unwrap_or_else(Uuid::new_v4); // FLAG
    let label = format!("job-{}", Uuid::new_v4()); // FLAG
    let seed = Uuid::new_v4().as_u128();
    let _ = (api_key_id, api_key, nonce, legacy, fresh, named, wrapped, id, label, seed);
}

pub fn new_csrf_token() -> String {
    Uuid::new_v4().to_string()
}

pub fn payload() -> Value {
    json!({ "token": Uuid::new_v4(), "request": Uuid::new_v4() }) // FLAG
}

pub fn qualified_payload() -> Value {
    json!({ "secret": uuid::Uuid::new_v4() })
}

#[cfg(test)]
mod tests {
    #[test]
    fn makes_rows() {
        let _ = uuid::Uuid::new_v4();
    }
}
