//! FIELD_REPORTS 2026-12-06 #10 and #11.

// ── #10: mapping an empty field to `None` refuses nothing ──
pub struct Discovery;

impl Discovery {
    pub fn handle_list_sponsors(&self, q: &str) -> Vec<u32> {
        let filter = if q.is_empty() { None } else { Some(q) };
        run(filter)
    }

    pub fn handle_list_sponsor_offers(&self, q: &str) -> Vec<u32> {
        let filter = if q.is_empty() { None } else { Some(q) };
        run(filter)
    }

    pub fn handle_get_sponsor(&self, id: u32) -> Vec<u32> {
        vec![id]
    }

    /// A `None` that *is* the fn's answer still refuses an index.
    pub fn sponsor_at(&self, i: usize) -> Option<u32> {
        if i >= 3 { None } else { Some(1) }
    }
}

fn run(filter: Option<&str>) -> Vec<u32> {
    filter.map(|_| vec![1]).unwrap_or_default()
}

// ── #11: a check one call down, a private helper, reads beside writes ──
pub struct Learning;

impl Learning {
    pub fn start_session(&self, id: u32) -> Result<(), String> {
        if id == 0 {
            return Err("no".into());
        }
        Ok(())
    }

    pub fn end_session(&self, id: u32) -> Result<(), String> {
        if id == 0 {
            return Err("no".into());
        }
        Ok(())
    }

    pub fn authorized_session(&self, id: u32) -> Result<u32, String> {
        if id == 0 {
            return Err("no".into());
        }
        Ok(id)
    }

    /// Its whole body is a call to a checked sibling.
    pub fn resume_session(&self, id: u32) -> Result<u32, String> {
        self.authorized_session(id)
    }

    /// A private helper the checked operations call.
    fn session_shard(&self) -> u32 {
        0
    }
}

pub struct Rewards;

impl Rewards {
    pub fn claim_reward(&self, id: u32) -> Result<(), String> {
        if id == 0 {
            return Err("no".into());
        }
        Ok(())
    }

    pub fn cancel_reward(&self, id: u32) -> Result<(), String> {
        if id == 0 {
            return Err("no".into());
        }
        Ok(())
    }

    pub fn ask_reward(&self, id: u32) -> Result<(), String> {
        if id == 0 {
            return Err("no".into());
        }
        Ok(())
    }

    /// A caller-scoped list: nothing targeted to refuse.
    pub fn list_my_rewards(&self) -> Vec<u32> {
        vec![]
    }

    /// The control: a write that skips what its three siblings check.
    pub fn redeem_reward(&self, id: u32) -> Result<(), String> {
        let _ = id;
        Ok(())
    }
}
