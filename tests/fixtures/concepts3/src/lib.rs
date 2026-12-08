//! Fixture for `concepts`: FIELD_REPORTS 2026-12-07 #47 and #52.

pub mod findings {
    pub fn strip_digits(s: &str) -> String {
        s.chars().filter(|c| !c.is_ascii_digit()).collect()
    }
}

pub mod tsconfig {
    pub fn strip_jsonc(s: &str) -> String {
        strip_trailing_commas(&s.replace("//", ""))
    }

    pub fn strip_trailing_commas(s: &str) -> String {
        s.replace(",}", "}")
    }
}

pub mod remote {
    pub fn strip_css_comments(s: &str) -> String {
        s.replace("/*", "")
    }
}

pub mod election {
    /// The rules, each of which a test can take out.
    pub struct ElectionRules {
        pub rule_election_a: bool,
        pub rule_election_b: bool,
    }
}

pub mod handover {
    /// The rules, each of which a test can take out.
    pub struct HandoverRules {
        pub rule_handover_a: bool,
        pub rule_handover_b: bool,
    }

    /// What happened that the properties are stated over.
    pub struct Seen {
        pub out_of_order: bool,
        pub released_running: bool,
    }
}

pub mod role {
    /// The rules, each of which a test can take out.
    pub struct RoleRules {
        pub rule_role_a: bool,
        pub rule_role_b: bool,
    }

    /// What happened that the properties are stated over.
    pub struct Seen {
        pub promoted_without_lease: bool,
        pub promoted_twice: bool,
    }
}

pub mod syncset {
    /// The rules, each of which a test can take out.
    pub struct SyncsetRules {
        pub rule_syncset_a: bool,
        pub rule_syncset_b: bool,
    }

    /// What happened that the properties are stated over.
    pub struct Seen {
        pub shrunk: bool,
        pub grew_late: bool,
    }
}

pub mod takeover {
    /// The rules, each of which a test can take out.
    pub struct TakeoverRules {
        pub rule_takeover_a: bool,
        pub rule_takeover_b: bool,
    }

    /// What happened that the properties are stated over.
    pub struct Seen {
        pub fenced: bool,
        pub stale_leader: bool,
    }
}

pub mod views {
    /// The rules, each of which a test can take out.
    pub struct ViewsRules {
        pub rule_views_a: bool,
        pub rule_views_b: bool,
    }

    /// What happened that the properties are stated over.
    pub struct Seen {
        pub split_view: bool,
        pub lagged: bool,
    }
}

pub mod failsafe {
    /// The rules, each of which a test can take out.
    pub struct FailsafeRules {
        pub rule_failsafe_a: bool,
        pub rule_failsafe_b: bool,
    }
}

pub mod plane {
    /// A point on the surface, in whole device pixels.
    pub struct Point {
        pub x: i32,
        pub y: i32,
    }
}

pub mod canvas {
    /// A point on the surface, in whole device pixels.
    pub struct Point {
        pub x: i32,
        pub y: i32,
    }
}
