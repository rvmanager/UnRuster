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

/// #48: two one-line lookups over one table, each searching its own field.
pub mod bills {
    pub struct Key {
        pub key: &'static str,
    }

    pub struct Tool {
        pub uses: Vec<Key>,
        pub contrasts: Vec<Key>,
    }

    pub static TOOLS: Vec<Tool> = Vec::new();

    /// Whether `key` is a question a tool raises.
    pub fn asks(key: &str) -> bool {
        TOOLS.iter().any(|t| t.uses.iter().any(|u| u.key == key))
    }

    /// Whether `key` is a contrast a tool draws.
    pub fn contrasts(key: &str) -> bool {
        TOOLS.iter().any(|t| t.contrasts.iter().any(|c| c.key == key))
    }
}

/// #37: two services' constructors, each building its own domain type.
pub mod services {
    use std::sync::Arc;

    #[derive(Clone)]
    pub struct Repo;
    pub struct Settings;
    pub struct Blocklist;

    pub struct ActivityDomain(Repo);
    impl ActivityDomain {
        pub fn new(r: Repo) -> Self {
            ActivityDomain(r)
        }
    }

    pub struct LearnDomain(Repo);
    impl LearnDomain {
        pub fn new(r: Repo) -> Self {
            LearnDomain(r)
        }
    }

    pub struct ActivityService {
        pub settings: Arc<Settings>,
        pub repo: Repo,
        pub blocklist: Arc<Blocklist>,
        pub activity_domain: ActivityDomain,
    }

    impl ActivityService {
        pub fn new(settings: Arc<Settings>, repo: Repo, blocklist: Arc<Blocklist>) -> Self {
            let activity_domain = ActivityDomain::new(repo.clone());
            Self { settings, repo, blocklist, activity_domain, }
        }
    }

    pub struct LearnService {
        pub settings: Arc<Settings>,
        pub repo: Repo,
        pub blocklist: Arc<Blocklist>,
        pub domain: LearnDomain,
    }

    impl LearnService {
        pub fn new(settings: Arc<Settings>, repo: Repo, blocklist: Arc<Blocklist>) -> Self {
            let domain = LearnDomain::new(repo.clone());
            Self { settings, repo, blocklist, domain, }
        }
    }
}
