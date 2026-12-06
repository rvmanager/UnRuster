# Field reports

unruster runs in the local gate of every repository it applies to (`~/.claude/CLAUDE.md`
"Quality gates"; FleetCptn ARCHITECTURE_BLUEPRINT §10.1). When it is wrong
there, the repository does not work around it: it reports here, and unruster is
fixed.

Report:

- a **false positive**: a gating or advisory row that is wrong;
- a **miss**: a defect one of its checks should have caught;
- a **parse failure** (an item it skipped or misread on code `rustc` accepts) or a **crash**;
- a **missing capability** that made you want to exclude a file, skip a check
  or narrow the root;
- a run that is too **slow** for the gate, or a message that **misled** you.

Never, in the repository: reshape correct code to dodge a row, exclude files,
skip checks, narrow the root, drop, weaken or pipe the gate step, or hand-write
a waiver. Until the fix lands, a verified false positive may carry the waiver
`--suggest-waivers` prints, its reason naming this report (`— unruster FIELD_REPORTS
<YYYY-MM-DD> #<n>`); `unruster waivers --orphaned` lists it once it earns nothing.

## Entry format

Newest at the bottom. One entry per defect.

```markdown
### <YYYY-MM-DD> #<n> — <check or command> — <repository>   [open]

- **Version:** `unruster --version`
- **Command:** the exact command, run from where
- **Row:** the row or message, verbatim
- **Code:** the smallest snippet that reproduces it, or `path:line` in the repository
- **Why it is wrong:** what the code does, and what the row claims
- **Waived meanwhile:** the waiver line, if one was added, and where
```

When fixed, unruster's session changes `[open]` to `[fixed in <version>]`,
adds the case to its tests (a not-a-finding case for a false positive, a seeded one for a miss) and adds a line to CHANGELOG.md.

## Reports

### 2026-12-06 #1 — blind spots: `view!` (Leptos) and `json!` bodies — KeelRoad, KnowBr   [fixed in 0.1.99]

- **Version:** unruster 0.1.98
- **Command:** `unruster audit --gating-only`, from `~/projects/KeelRoad`
- **Row:** `(blind spots: 1462 macro body(ies) not analyzed — view! ×1276, json! ×177, macro_rules! ×9; in Server/Bosun/src/domain/ap/remittance.rs, … and 130 more file(s).)`
- **Code:** any Leptos `view! { … }` in KeelRoad's portals; KnowBr has 46 (`Argus/src/app.rs`, `Chopper/src/app.rs`, `Denarius/src/app.rs`)
- **Why it is wrong:** a missing capability, not a false row: every call, field use and closure inside a `view!` or `json!` body is invisible to callers, dead-code and the other checks, so the web portals are largely unanalysed while the gate says clean. Expected: parse `view!` (RSX-like) and `json!` bodies, at least for the Rust expressions inside them.
- **Waived meanwhile:** nothing

### 2026-12-06 #2 — error-swallows (match-err-wild): an `Err(_)` arm that returns an error — StoreBis   [open]

- **Version:** unruster 0.1.98
- **Command:** `unruster audit --gating-only`, from the StoreBis repository root
- **Row:** `error-swallows	match-err-wild	0.65	io	Server::Toolbox::storebis-config::credentials::load_from	Server/Toolbox/storebis-config/src/credentials.rs:99`
- **Code:**
  ```rust
  let raw = match std::fs::read_to_string(dir.join(name)) {
      Ok(raw) => raw,
      Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
          return Err(CredentialError::Missing((*name).to_owned()));
      }
      // Reported by name only: the cause might say more than it should.
      Err(_) => return Err(CredentialError::Unreadable((*name).to_owned())),
  };
  ```
- **Why it is wrong:** `explain error-swallows` says `match … Err(_) =>` "drop error and value and carry on". This arm does not carry on: it returns an error, so the failure propagates and only its cause is replaced, which is exactly `.map_err(|_| Unreadable(name))?`, the kind the check ranks as "still propagates, so the caller can act" and keeps under the gate. Dropping the cause is deliberate here (a credential file's I/O error may quote its contents' path or more). Expected: an `Err(_)` arm whose body is `return Err(…)` (or `Err(…)` as the match's value in a `?`/return position) scores as `.map_err(|_|)`, not as a swallow.
- **Waived meanwhile:** `// unruster: ok(error-swallows/match-err-wild) 2026-12-06 — the arm returns an error, only the cause is dropped (by design) — unruster FIELD_REPORTS 2026-12-06 #2`, above `Server/Toolbox/storebis-config/src/credentials.rs:99`
- **Also in TorqStead** (same version and command): `Server/Toolbox/tq-config/src/credentials.rs:100` (the same code), and `Server/Dyno/src/yap.rs:127`, `match self.seen.lock() { Ok(seen) => pick(&seen), Err(_) => return Err("the stand-in's record is poisoned".into()) }`, scored `io` though a `Mutex::lock` is no I/O. Waived there with this report's number.

### 2026-12-06 #3 — concepts (signature): two different `KeyId` types matched by name across crates — StoreBis   [open]

- **Version:** unruster 0.1.98
- **Command:** `unruster audit --gating-only`, from the StoreBis repository root
- **Row:** `concepts	signature	0.70	3	id	() -> KeyId	Server/Toolbox/storebis-grant/src/lib.rs:153	Server::Toolbox::storebis-grant::PublicKey::id	duplicate	Server::Toolbox::storebis-seal::Key::id Server/Toolbox/storebis-seal/src/lib.rs:98  Server::Toolbox::storebis-seal::Header::key_id Server/Toolbox/storebis-seal/src/lib.rs:307`
- **Code:**
  ```rust
  // storebis-grant/src/lib.rs: an Ed25519 grant key's id (D21)
  pub type KeyId = [u8; 8];
  impl PublicKey { pub fn id(&self) -> KeyId { /* SHA-256 of the public key, first 8 bytes */ } }

  // storebis-seal/src/lib.rs: a symmetric key's id in the sealed format (FORMAT.md, "Keys")
  pub struct KeyId(pub [u8; KEY_ID_LEN]); // KEY_ID_LEN = 16
  impl Key { pub fn id(&self) -> KeyId { /* labelled SHA-256, first 16 bytes */ } }
  impl Header { pub fn key_id(&self) -> KeyId { /* the scope key's id, read from the header */ } }
  ```
- **Why it is wrong:** the "one interface" is two unrelated types that share a spelling: `storebis_grant::KeyId` is an 8-byte array alias, `storebis_seal::KeyId` a 16-byte newtype, for different keys under different specifications. No common declaration could serve both without coupling the grant crate to the sealed format. Within storebis-seal, `Key::id` computes a key's id and `Header::key_id` reads the reference to it a header carries: the concept is declared once (`KeyId`), and these are its producer and a reader, not two copies. Expected: resolve the return type's path (crate-qualified) before clustering signatures, so a type name declared separately in two crates is two types; and do not report a producer and an accessor of one newtype as cognates.
- **Waived meanwhile:** `// unruster: ok(concepts/signature:id) 2026-12-06 — storebis_grant::KeyId and storebis_seal::KeyId are different types — unruster FIELD_REPORTS 2026-12-06 #3`, above `Server/Toolbox/storebis-grant/src/lib.rs:153`

### 2026-12-06 #4 — concepts (newtype): two crates' `Result` aliases over their own `Error` reported as one concept — TorqStead   [open]

- **Version:** unruster 0.1.98
- **Command:** `unruster audit --gating-only`, from the TorqStead repository root
- **Row:** `concepts	newtype	0.75	2	result	(std::result::Result<T, Error>)	Server/Toolbox/tq-edge/src/lib.rs:63	Server::Toolbox::tq-edge::Result	duplicate	Server::Toolbox::tq-wallet::Result Server/Toolbox/tq-wallet/src/lib.rs:36`
- **Code:**
  ```rust
  // Server/Toolbox/tq-edge/src/lib.rs
  pub enum Error { Disk(std::io::Error), NotClaimed, Refused(tonic::Status), Away(String), Corrupt(String) }
  pub type Result<T> = std::result::Result<T, Error>;
  // Server/Toolbox/tq-wallet/src/lib.rs
  pub enum Error { Signing(String), Pass(String) }
  pub type Result<T> = std::result::Result<T, Error>;
  ```
- **Why it is wrong:** the two aliases name different types: each `Error` is its own crate's enum, with unrelated variants. A crate-local `Result<T>` over the crate's `Error` is the standard Rust idiom (std::io::Result, fmt::Result), not a duplicated concept; merging them would couple a Wallet pass signer to the edge devices' link. Same root as #3: the alias's target is compared by spelling (`Error`) instead of by the resolved, crate-qualified path. Expected: resolve `Error` per crate before clustering; and treat `type Result<T> = std::result::Result<T, <this crate's Error>>` as idiomatic, never a duplicate.
- **Waived meanwhile:** the line `--suggest-waivers` prints, above `Server/Toolbox/tq-edge/src/lib.rs:63`, reason naming this report.

### 2026-12-06 #5 — error-swallows (.unwrap_or_default): a Leptos query-map lookup scored as I/O — TorqStead   [open]

- **Version:** unruster 0.1.98
- **Command:** `unruster audit --gating-only`, from the TorqStead repository root
- **Row:** `error-swallows	.unwrap_or_default	0.60	io	Server::Showroom::app::BookForm	Server/Showroom/src/app.rs:1452`
- **Code:**
  ```rust
  let query = use_query_map();
  let read = |k: &str| {
      if tracked { query.read().get(k) } else { query.read_untracked().get(k) }
      .unwrap_or_default()
  };
  ```
- **Why it is wrong:** nothing failed and nothing did I/O. `query.read()` is a Leptos signal read (a borrow of the current `ParamsMap`), and `ParamsMap::get` returns `Option<String>`: `None` means the address has no such parameter, and "" is exactly what the page means by an absent one. There is no `Result` anywhere in the chain. The `io` effect seems to come from the method name `read`. Expected: classify the effect from the receiver's type, or at least do not treat `.read()`/`.read_untracked()` on a signal (Leptos `use_query_map`, `RwSignal`, `Memo`) as I/O; an `Option` from a map `get` is absence, not a swallowed failure.
- **Waived meanwhile:** the line `--suggest-waivers` prints, above `Server/Showroom/src/app.rs:1452`, reason naming this report.

### 2026-12-06 #6 — error-swallows (.unwrap_or_else): `Option` fallbacks with an `unknown` effect gate at 0.65 — TorqStead   [open]

- **Version:** unruster 0.1.98
- **Command:** `unruster audit --gating-only`, from the TorqStead repository root
- **Rows:**
  - `error-swallows	.unwrap_or_else	0.65	unknown	Server::Showroom::app::DayStepper	Server/Showroom/src/app.rs:662`
  - `error-swallows	.unwrap_or_else	0.65	unknown	Server::Showroom::app::Parking	Server/Showroom/src/app.rs:747`
- **Code:**
  ```rust
  // 662: shift_day is a pure calendar function (no I/O), `None` when the text is not a date
  fn shift_day(iso: &str, days: i64) -> Option<String> { /* parse().ok()?, arithmetic */ }
  let next = move || shift_day(&value(), 1).unwrap_or_else(value);
  // 747: the error of `day` (a Resource<Result<…>>) is rendered by the same component's view
  let shown = move || day.get().and_then(Result::ok).flatten();
  let shown_date = move || shown().map(|d| d.date).unwrap_or_else(date);
  //   …inside view!: day.get().map(|d| match d { Err(e) => view! { <p class="error">…</p> }, … })
  ```
- **Why it is wrong:** at 662 the effect is not unknown: `shift_day` is a local, visible, I/O-free function whose only fallible step is a `parse().ok()` of a string in hand, i.e. `decode`, the lowest tier; the fallback (the stepper stays on the shown day) is the documented behaviour of a function that answers "no such day". At 747 the dropped error is not lost: the component renders `day`'s `Err` in its view (app.rs, the `Transition` below), and these closures only pick the date to label the stepper with meanwhile. Both are UI display policies with no external effect, yet score above the 0.55 gate only because the effect is `unknown` and the fallback substitutes. Expected: infer the effect of a call to a crate-local function from its body (pure → decode); and once view! bodies are read (#1), count a resource's `Err` rendered in the same component as handled.
- **Waived meanwhile:** the lines `--suggest-waivers` prints, above `Server/Showroom/src/app.rs:662` and `:747`, reason naming this report.

### 2026-12-06 #7 — near-clones: typed wrappers over two different generated RPCs — TorqStead   [open]

- **Version:** unruster 0.1.98
- **Command:** `unruster audit --gating-only`, from the TorqStead repository root
- **Row:** `near-clones	move_job/close_job	0.80	1	2	46	move_job→close_job	Server/Toolbox/tq-yap/src/lib.rs:162	Server::Toolbox::tq-yap::Client::move_job	Server/Toolbox/tq-yap/src/lib.rs:172	Server::Toolbox::tq-yap::Client::close_job	free`
- **Code:**
  ```rust
  pub async fn move_job(&self, mut r: MoveJobRequest) -> YapResult<Job> {
      r.yaproom_id = self.yaproom_id();
      WorkServiceClient::new(self.channel.clone()).move_job(self.request(r)).await?
          .into_inner().job.ok_or(Error::Answer("no job"))
  }
  pub async fn close_job(&self, mut r: CloseJobRequest) -> YapResult<Job> {
      r.yaproom_id = self.yaproom_id();
      WorkServiceClient::new(self.channel.clone()).close_job(self.request(r)).await?
          .into_inner().job.ok_or(Error::Answer("no job"))
  }
  ```
- **Why it is wrong:** these are a client's one-method-per-RPC surface over tonic's generated `WorkServiceClient`: each takes its own request type and calls a different RPC (`MoveJob`, `CloseJob`), whose replies are different generated types that happen to share a `job` field. The shared part is already factored (`yaproom_id`, `request`); the rest cannot be written once without a macro (which unruster then cannot read) or a trait over generated request/response types, both worse than two five-line methods. Expected: do not report as near-clones two methods whose only differences are the generated RPC method they call and its request/response types; or rank such pairs below the gate.
- **Waived meanwhile:** the line `--suggest-waivers` prints, above `Server/Toolbox/tq-yap/src/lib.rs:162`, reason naming this report.

### 2026-12-06 #8 — dead-code: Leptos `#[server]` functions used through their generated struct — TorqStead   [open]

- **Version:** unruster 0.1.98
- **Command:** `unruster audit --gating-only`, from the TorqStead repository root
- **Rows:**
  - `dead-code	fn	pub	Server::Pitwall::devices::make_device	Server/Pitwall/src/devices.rs:123`
  - `dead-code	fn	pub	Server::Pitwall::work::open_visit	Server/Pitwall/src/work.rs:458`
  - `dead-code	fn	pub	Server::Pitwall::work::line_done	Server/Pitwall/src/work.rs:877`
  - `dead-code	fn	pub	Server::Pitwall::work::answer_by_phone	Server/Pitwall/src/work.rs:1092`
- **Code:**
  ```rust
  // Server/Pitwall/src/work.rs
  #[server]
  pub async fn open_visit(appointment: String) -> Result<(), ServerFnError> { … }
  // Server/Pitwall/src/board.rs
  let open = ServerAction::<OpenVisit>::new();   // <ActionForm action=open> in the view
  ```
- **Why it is wrong:** Leptos's `#[server]` turns `fn open_visit` into a server function whose client call is the generated struct `OpenVisit` (the PascalCase of the name, or `#[server(Name)]`): `ServerAction::<OpenVisit>`, `ActionForm`, `.dispatch(OpenVisit { … })` are its uses, and the function body runs when the browser posts to it. Pitwall has 39 `#[server]` functions; only these four are reported, and the others escape by accident: their action's local variable has the function's name (`let check_in = ServerAction::<CheckIn>::new()`), which dead-code appears to count as a use of `fn check_in` (a name match on a local binding, a miss waiting to happen the other way). Expected: for a `#[server]`/`#[server(…)]` fn, count references to its generated struct (`CamelCase(name)`, or the name given in the attribute) as uses of the fn; and do not count a same-named local variable as a use of a fn.
- **Waived meanwhile:** the lines `--suggest-waivers` prints, above each of the four, reason naming this report.

### 2026-12-06 #9 — dead-code: methods of a never-constructed type escape when their names are called on other types — KnowBr   [open]

- **Version:** unruster 0.1.98
- **Command:** `unruster dead-code --top 0`, from the KnowBr repository root
- **Row:** none (a miss). `UserDomain::new`, `get_user`, `get_user_by_public_id`, `update_user`, `update_public_user`, `delete_user`, `get_profile`, `update_profile`, `get_settings`, `update_settings` and `search_users` were not reported; four other methods of the same impl (`get_users_by_public_ids`, `get_internal_id_by_public`, `create_profile`, `delete_profile`) were.
- **Code:** `Rust-Server/src/domain/user.rs` (now deleted): `pub struct UserDomain { shard_router: Arc<ShardRouter> }` with `impl UserDomain { pub fn new(..) -> Self; pub async fn get_user(&self, ..); pub async fn update_settings(&self, ..); … }`. The only reference to `UserDomain` in the whole tree was `pub use user::{UserDomain, …}` in `domain/mod.rs`. Other types do have called methods named `new`, `get_user`, `update_settings`, `get_profile` (`ShardRepo`, `UserServiceImpl`, …).
- **Why it is wrong:** `UserDomain` is never constructed, so none of its methods can run, yet each one whose bare name is called on some other receiver counts as used. `callers UserDomain::get_user` itself answers 0 resolved sites, so the information is there. Expected: a type that is never constructed makes all its inherent methods dead; at least, when no site resolves to `<Type>::<method>`, a bare-name match on another receiver should not keep the method alive.
- **Waived meanwhile:** nothing (the module was deleted).

### 2026-12-06 #10 — validation-drift: `if s.is_empty() { None } else { Some(..) }` counted as validation — KnowBr   [open]

- **Version:** unruster 0.1.98
- **Command:** `unruster validation-drift --top 0`, from the KnowBr repository root
- **Rows:**
  - `0.72	…::CorporateSponsorServiceImpl::*corporate*	Rust-Server/src/services/corporate_sponsor_service/discovery.rs:50	…::handle_get_corporate_sponsor	(checked: handle_list_corporate_sponsors handle_list_available_corporate_offers handle_get_corporate_offer)`
  - `0.72	(same cohort)	Rust-Server/src/services/corporate_sponsor_service/discovery.rs:239	…::handle_list_corporate_sponsors_by_category`
  - `0.72	…::DailyLearnServiceImpl::*daily*	Rust-Server/src/services/daily_learn_service.rs:187	…::start_daily_learn_session	(checked: get_today_daily_learn list_daily_learns complete_daily_learn)`
  - `0.72	(same cohort)	Rust-Server/src/services/daily_learn_service.rs:292	…::replace_daily_learn`
- **Code:** the "checked" siblings' only validation sites per `unruster asserts` are `guard-return-none`, e.g. `discovery.rs:17`:
  ```rust
  let search_query = if req.search_query.is_empty() {
      None
  } else {
      Some(req.search_query.as_str())
  };
  ```
  and `daily_learn_service.rs:98` (`if let Some(cid) = entry.content_header_id { … } else { None }`).
- **Why it is wrong:** mapping an empty proto field to `None` refuses nothing; it is not the function deciding what it accepts. `explain validation-drift` lists `if … { return Err(…) }`, `bail!` and `if … { Err(e) } else { Ok(v) }`, not `None`. Counting it inverts the verdict: `handle_list_corporate_sponsors_by_category` does refuse input (`CorporateIndustryCategory::try_from(req.category).map_err(|_| Status::invalid_argument("Invalid category"))?`) and is reported as the unchecked one, while its sibling that silently drops a bad category filter is "checked". The flagged daily-learn handlers validate through `from_proto_uuid_required(..)?` and the domain call, exactly like their siblings. Expected: do not count `None`-returning guards (or `if … { None } else { Some(..) }` expressions) as validation.
- **Waived meanwhile:** the lines `unruster validation-drift --suggest-waivers` prints, above each of the four fns, reason naming this report.

### 2026-12-06 #11 — validation-drift: siblings whose check is in the callee they delegate to, or that have nothing to check — KnowBr   [open]

- **Version:** unruster 0.1.98
- **Command:** `unruster validation-drift --top 0`, from the KnowBr repository root
- **Rows (all score >= 0.70):**
  - `Rust-Server/src/domain/learning.rs:393	LearningDomain::get_session	(checked: start_session end_session get_session_with_results get_authorized_session)`
  - `Rust-Server/src/services/zone_service/crud.rs:187	ZoneServiceImpl::handle_get_or_create_direct_zone` and `:220	handle_get_zone	(checked: handle_create_zone handle_update_zone handle_delete_zone)`
  - `Rust-Server/src/domain/zone.rs:372	ZoneDomain::get_zone_member_count` and `:580	get_zone_shard_repo	(checked: get_zone list_zone_members get_or_create_one_on_one_zone)`
  - `Rust-Server/src/domain/wallet/mod.rs:632	lock_single_wallet_cash	(checked: lock_two_wallets_cash_and_pts lock_two_wallets_pts lock_two_wallets_cash)`
  - `Rust-Server/src/services/individual_sponsor_service/rewards.rs:748	handle_list_my_individual_rewards` and `:847	handle_list_available_individual_rewards	(checked: handle_ask_individual_sponsor_for_reward handle_claim_individual_reward handle_cancel_individual_reward)`
- **Code:**
  ```rust
  // learning.rs: the whole body is a call to a sibling the row itself lists as checked
  pub async fn get_session(&self, caller: &CompositeUserUuid, session_id: &Uuid) -> Result<LearningSession, ServiceError> {
      let caller_uuid = caller.internal_user_id();
      let shard_repo = self.get_shard_repo();
      self.get_authorized_session(&shard_repo, session_id, &caller_uuid).await
  }
  // wallet/mod.rs: one row, so "not found" is `.ok_or_else`; the siblings fetch two rows and need `if rows.len() != 2 { return Err(..) }`
  row.map(|(cash,)| cash).ok_or_else(|| ServiceError::NotFound("Wallet not found".into()))
  ```
  `handle_get_zone` and `handle_get_or_create_direct_zone` call `ZoneDomain::get_zone` / `get_or_create_one_on_one_zone`, which authorize; `get_zone_member_count` is a one-line count called after `list_zone_members` authorized; `get_zone_shard_repo` is a private routing helper; the two reward lists read rows scoped to the caller's own id, with no target resource to own.
- **Why it is wrong:** none of these misses a line its siblings have. Either the check happens one call down (in a sibling, in the domain fn it delegates to, or as `.ok_or_else` because there is one row instead of two), or the function has no input to refuse (a caller-scoped list beside id-targeted mutations, a routing helper beside authorized operations). Expected: credit a fn whose validation is in a callee from the same impl/cohort (at minimum a callee the row itself lists as checked), and do not put caller-scoped reads with id-targeted mutations, or private helpers with public operations, in one cohort.
- **Waived meanwhile:** the lines `unruster validation-drift --suggest-waivers` prints, above each of the eight fns, reason naming this report.

### 2026-12-06 #12 — error-swallows (.unwrap_or_else / .unwrap_or_default): an `Option` that means absence, defaulted, gates as a swallowed error — KnowBr   [open]

- **Version:** unruster 0.1.98
- **Command:** `unruster audit --gating-only` (and `unruster error-swallows --hide-infallible --hide-logged --min-score 0.55`), from the KnowBr repository root
- **Rows (17, three shapes):**
  - an optional parameter or field defaulted by a generator, no call in the chain at all: `error-swallows	.unwrap_or_else	0.65	unknown	Rust-Server::db::shard_repo::content::ShardRepo::create_content_header	Rust-Server/src/db/shard_repo/content.rs:596`, likewise `images.rs:118`, `individual_sponsor.rs:423` and `:660`, `domain/payment/refund.rs:56` and `:142`, `services/learning_service.rs:301`
  - an optional proto timestamp from the client (`Option<&Timestamp>` through the `Option`-returning `from_proto_timestamp`), absent → server time: `services/activity_service.rs:134`, `device_service.rs:140`, `learning_service.rs:241` and `:294`, `corporate_sponsor_service/offers.rs:37`, and the policy helper itself `transform/timestamp.rs:33` (`from_proto_timestamp_or_now`)
  - the `Result` already handled earlier in the same chain, the default only on the `Option` left: `error-swallows	.unwrap_or_else	0.80	io	Rust-Server::domain::promoted::config::PromotedConfig::load	Rust-Server/src/domain/promoted/config.rs:49`, `domain/recommendation/mod.rs:122` (`.unwrap_or_default`, 0.60), `services/zone_service/invitations.rs:412` (`.unwrap_or_default` after a logged `.unwrap_or_else(|e| { warn!(..); None })`)
- **Code:**
  ```rust
  // optional id parameter: "use the caller's id, or mint one"
  let id = content_id.copied().unwrap_or_else(Uuid::now_v7);
  // a session that has not ended yet ends now
  let end_time = session.ended_at.unwrap_or_else(Utc::now);
  // error propagated by `?`; None = the config row is absent → the defaults
  sqlx::query_as::<_, Self>(..).fetch_optional(pool).await?.unwrap_or_else(Self::defaults)
  shard_repo.get_pipeline_engagement(&user_id).await?.unwrap_or_default()
  // error logged one step earlier; None = no such user → empty name
  .get_user_global_public(&id).await
      .unwrap_or_else(|e| { warn!(target: "zone_service", "..: {}", e); None })
      .map(|u| u.public_display_name)
      .unwrap_or_default();
  ```
- **Why it is wrong:** no failure is discarded in any of them. The `Option` is the parameter's or field's own optionality (a caller that supplies no id, a client that sends no timestamp, a session still open), or what is left after `?` propagated the error (`.await?.unwrap_or_*`) or an earlier logged `unwrap_or_else` handled it. The rows say "an external effect happened and the only report of whether it worked was discarded"; here there is either no effect in the expression (`unknown` effect + the substituting term reaches 0.65) or the effect's report was propagated. Related to #6 (Option fallbacks with an `unknown` effect) but a different cause: here there is no call to infer, or the `Result` was consumed by `?` / a handled `unwrap_or_else` before the fallback. Expected: only gate a fallback whose receiver is the `Result` of a fallible call (or its `.ok()`); do not gate one on a plain `Option` binding, parameter or field, nor on the `Option` that remains after `?` or after an earlier handled `unwrap_or_else`/`match` in the same chain.
- **Waived meanwhile:** the lines `unruster error-swallows --suggest-waivers` prints, above each of the 17 sites, reason naming this report.

### 2026-12-06 #13 — error-swallows (let-_): `let _ = expr?;` where `?` propagates the error — KnowBr   [open]

- **Version:** unruster 0.1.98
- **Command:** `unruster audit --gating-only`, from the KnowBr repository root
- **Row:** `error-swallows	let-_	0.65	io	Rust-Server::services::user_service::UserServiceImpl::update_user_profile	Rust-Server/src/services/user_service.rs:764`
- **Code:**
  ```rust
  // Ensure profile exists (creates default if missing)
  let _ = shard_repo
      .get_user_profile(&user.internal_user_id())
      .await
      .map_err(|e| {
          error!(target: "user", "update_user_profile: Failed to ensure profile exists: {}", e);
          Status::from(e)
      })?;
  ```
- **Why it is wrong:** the `?` returns the error to the caller (after logging it); `let _` discards only the `Ok` value, a profile the call is made for its side effect of creating. Nothing is swallowed. Expected: a `let _ = …?;` (the initializer's outermost expression is a `?`) is not an error swallow.
- **Waived meanwhile:** the line `--suggest-waivers` prints, above `Rust-Server/src/services/user_service.rs:764`, reason naming this report.
