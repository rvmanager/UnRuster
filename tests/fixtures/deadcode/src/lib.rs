//! FIELD_REPORTS 2026-12-06 #8 (Leptos `#[server]`) and #9 (methods of a
//! type nothing constructs).

// ── #8 ──
#[server]
pub async fn open_visit(appointment: String) -> Result<(), ServerFnError> {
    Ok(())
}

#[server(SaveAll, "/api")]
pub async fn save_everything() -> Result<(), ServerFnError> {
    Ok(())
}

#[server(name = Ping)]
pub async fn ping_server() -> Result<(), ServerFnError> {
    Ok(())
}

/// Never used: its struct `CheckIn` is named nowhere. A local of the same name
/// in a `view!` must not keep it alive.
#[server]
pub async fn check_in() -> Result<(), ServerFnError> {
    Ok(())
}

#[component]
pub fn Board() -> impl IntoView {
    let open = ServerAction::<OpenVisit>::new();
    let check_in = ServerAction::<Unrelated>::new();
    let save = move || SaveAll {}.dispatch();
    let ping = move || Ping {}.dispatch();
    view! {
        <ActionForm action=open/>
        <ActionForm action=check_in/>
        <button on:click=move |_| save()>"Save"</button>
        <button on:click=move |_| ping()>"Ping"</button>
    }
}

// ── #9 ──
pub struct UserDomain {
    pub shards: u32,
}

impl UserDomain {
    pub fn new(shards: u32) -> Self {
        UserDomain { shards }
    }

    pub fn get_user(&self) -> u32 {
        self.shards
    }

    pub fn only_here(&self) -> u32 {
        self.shards
    }
}

pub struct Repo;

impl Repo {
    pub fn new() -> Self {
        Repo
    }

    pub fn get_user(&self) -> u32 {
        1
    }
}

pub fn service() -> u32 {
    Repo::new().get_user()
}

/// A plain fn sharing a `#[server]` fn's name is not kept alive by that fn's
/// struct.
pub mod other {
    pub fn open_visit() {}
}

pub mod generated;
