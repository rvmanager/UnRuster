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

// ── #20: a post-condition, and a guard on an input the fn does not take ──
pub struct Images;

impl Images {
    /// An INSERT: nothing to refuse, and no sibling's check is about its input.
    pub async fn create_display_meta(&self, owner: &str) -> Result<u32, String> {
        let _ = owner;
        Ok(1)
    }

    /// `result` is the outcome of its own UPDATE: a post-condition.
    pub async fn update_display_meta(&self, meta_id: u32) -> Result<(), String> {
        let result = Db.execute(meta_id).await;
        if result.rows_affected() == 0 {
            return Err("not found".into());
        }
        Ok(())
    }

    pub fn create_display_binary(&self, image_data: &[u8]) -> Result<(), String> {
        if image_data.is_empty() {
            return Err("empty".into());
        }
        Ok(())
    }

    pub fn upsert_display_binary(&self, image_data: &[u8]) -> Result<(), String> {
        if image_data.is_empty() {
            return Err("empty".into());
        }
        Ok(())
    }
}

pub struct Db;
pub struct Done(u64);

impl Db {
    pub async fn execute(&self, x: u32) -> Done {
        Done(u64::from(x))
    }
}

impl Done {
    pub fn rows_affected(&self) -> u64 {
        self.0
    }
}

// ── #26: a read named by its noun, beside the writes of its record ──
pub mod dunning {
    pub fn create_schedule(id: u32, name: &str) -> Result<(), String> {
        if name.is_empty() || id == 0 {
            return Err("bad".into());
        }
        Ok(())
    }

    pub fn archive_schedule(id: u32) -> Result<(), String> {
        if id == 0 {
            return Err("bad".into());
        }
        Ok(())
    }

    pub fn restore_schedule(id: u32) -> Result<(), String> {
        if id == 0 {
            return Err("bad".into());
        }
        Ok(())
    }

    /// Runs one SELECT.
    pub fn schedule(id: u32) -> Result<String, String> {
        let sql = "SELECT * FROM collect_schedules WHERE id = $1";
        Ok(format!("{sql} {id}"))
    }
}

// ── #35: fee-schedule lookups beside the ledger writes sharing `fee` ──
pub struct Payments {
    pub default_bps: i32,
}

pub struct Wallet {
    pub bps: Option<i32>,
}

impl Payments {
    pub async fn record_stripe_fee(&self, amount: i64) -> Result<(), String> {
        if amount <= 0 {
            return Err("amount".into());
        }
        Ok(())
    }

    pub async fn record_platform_fee(&self, amount: i64) -> Result<(), String> {
        if amount <= 0 {
            return Err("amount".into());
        }
        Ok(())
    }

    pub async fn refund_platform_fee(&self, amount: i64) -> Result<(), String> {
        if amount <= 0 {
            return Err("amount".into());
        }
        Ok(())
    }

    /// A sync read of the fee schedule: no channel to refuse through.
    pub fn effective_transfer_fee_bps(&self, wallet: &Wallet) -> i32 {
        wallet.bps.unwrap_or(self.default_bps)
    }

    pub fn calculate_withdrawal_fee(&self, amount: i64) -> i64 {
        amount * i64::from(self.default_bps) / 10_000
    }
}
