//! FIELD_REPORTS 2026-12-06 #7: a client's one-method-per-RPC surface, beside
//! a pair that drifted.

pub struct Client {
    channel: u32,
    room: u32,
}

pub struct MoveJobRequest {
    pub room: u32,
}
pub struct CloseJobRequest {
    pub room: u32,
}
pub struct Job;
pub struct Reply {
    pub job: Option<Job>,
}

pub struct WorkServiceClient;
impl WorkServiceClient {
    pub fn new(_c: u32) -> Self {
        WorkServiceClient
    }
    pub fn move_job(&self, _r: MoveJobRequest) -> Result<Reply, String> {
        Ok(Reply { job: None })
    }
    pub fn close_job(&self, _r: CloseJobRequest) -> Result<Reply, String> {
        Ok(Reply { job: None })
    }
}

impl Client {
    pub fn move_job(&self, mut r: MoveJobRequest) -> Result<Job, String> {
        r.room = self.room;
        WorkServiceClient::new(self.channel)
            .move_job(r)?
            .job
            .ok_or_else(|| "no job".to_string())
    }

    pub fn close_job(&self, mut r: CloseJobRequest) -> Result<Job, String> {
        r.room = self.room;
        WorkServiceClient::new(self.channel)
            .close_job(r)?
            .job
            .ok_or_else(|| "no job".to_string())
    }
}

/// The control: one copy's limit was fixed, the other's was not.
pub fn clamp_width(v: u32, scale: u32) -> u32 {
    let base = v.saturating_sub(1).max(1);
    let scaled = base.saturating_mul(scale).saturating_add(scale / 2);
    if scaled > 4096 { 4096 } else { scaled.max(1) }
}

pub fn clamp_height(v: u32, scale: u32) -> u32 {
    let base = v.saturating_sub(1).max(1);
    let scaled = base.saturating_mul(scale).saturating_add(scale / 2);
    if scaled > 2048 { 4096 } else { scaled.max(1) }
}
