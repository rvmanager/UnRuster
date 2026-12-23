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

### 2026-12-06 #2 — error-swallows (match-err-wild): an `Err(_)` arm that returns an error — StoreBis   [fixed in 0.1.100]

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
- **Resolution (0.1.100):** an `Err(_)` arm whose value is an error (`return Err(…)`, `Err(…)`, `bail!`) is its own kind, `match-err-return`, scored like `.map_err(|_|)` (io: 0.40, below the gate). The waivers above no longer earn anything; `unruster waivers --orphaned` lists them. Test: `tests/fixtures/swallows`.

### 2026-12-06 #3 — concepts (signature): two different `KeyId` types matched by name across crates — StoreBis   [fixed in 0.1.100]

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
- **Resolution (0.1.100):** a type name declared in more than one crate is qualified by the declaring crate before signatures and newtype targets are compared, so `storebis_grant::KeyId` and `storebis_seal::KeyId` are two types. `Key::id` and `Header::key_id`, one crate and one type, still share a cluster, as an advisory pair at 0.58. Test: `tests/fixtures/concepts`.

### 2026-12-06 #4 — concepts (newtype): two crates' `Result` aliases over their own `Error` reported as one concept — TorqStead   [fixed in 0.1.100]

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
- **Resolution (0.1.100):** same fix as #3: each crate's `Error` is its own type, so the two `Result` aliases no longer cluster. Test: `tests/fixtures/concepts`.

### 2026-12-06 #5 — error-swallows (.unwrap_or_default): a Leptos query-map lookup scored as I/O — TorqStead   [fixed in 0.1.100]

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
- **Resolution (0.1.100):** a receiver that is an `if`/`match`/block counts as an `Option` when every branch is one (here two map lookups), so the site is an `option-default` (benign). Test: `tests/fixtures/swallows`.

### 2026-12-06 #6 — error-swallows (.unwrap_or_else): `Option` fallbacks with an `unknown` effect gate at 0.65 — TorqStead   [fixed in 0.1.100]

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
- **Resolution (0.1.100):** a fallback passed by name has an arity: a local `let value = move || …`, a crate fn with no parameters, or a known nullary constructor (`Utc::now`, `Uuid::now_v7`, `…::new`, `…::default`) can only be an `Option`'s. A crate fn declared `-> Option<…>` (here `shift_day`) also makes the receiver an `Option`. Both sites are now `option-default` (benign). Test: `tests/fixtures/swallows`.

### 2026-12-06 #7 — near-clones: typed wrappers over two different generated RPCs — TorqStead   [fixed in 0.1.100]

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
- **Resolution (0.1.100):** a pair whose only differences are each fn's own name in its body (`.move_job(…)` vs `.close_job(…)`, `MoveJobRequest` vs `CloseJobRequest`) is ranked down by 0.20, like trait boilerplate: 0.80 → 0.60, below the gate, still listed. Test: `tests/fixtures/nearclones`.

### 2026-12-06 #8 — dead-code: Leptos `#[server]` functions used through their generated struct — TorqStead   [fixed in 0.1.100]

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
- **Resolution (0.1.100):** a `#[server]` fn is alive when its generated struct is referenced anywhere (the PascalCase of its name, `#[server(Name, …)]` or `#[server(name = Name)]`), keyed by the fn's own site so a plain fn of the same name elsewhere is not rescued. A `view!`/`json!` body read in full no longer has its raw identifiers counted, so a local `check_in` in a view no longer keeps `fn check_in` alive. KeelRoad's 176 dead-code waivers and TorqStead's 8 now earn nothing. Test: `tests/fixtures/deadcode`.

### 2026-12-06 #9 — dead-code: methods of a never-constructed type escape when their names are called on other types — KnowBr   [fixed in 0.1.100]

- **Version:** unruster 0.1.98
- **Command:** `unruster dead-code --top 0`, from the KnowBr repository root
- **Row:** none (a miss). `UserDomain::new`, `get_user`, `get_user_by_public_id`, `update_user`, `update_public_user`, `delete_user`, `get_profile`, `update_profile`, `get_settings`, `update_settings` and `search_users` were not reported; four other methods of the same impl (`get_users_by_public_ids`, `get_internal_id_by_public`, `create_profile`, `delete_profile`) were.
- **Code:** `Rust-Server/src/domain/user.rs` (now deleted): `pub struct UserDomain { shard_router: Arc<ShardRouter> }` with `impl UserDomain { pub fn new(..) -> Self; pub async fn get_user(&self, ..); pub async fn update_settings(&self, ..); … }`. The only reference to `UserDomain` in the whole tree was `pub use user::{UserDomain, …}` in `domain/mod.rs`. Other types do have called methods named `new`, `get_user`, `update_settings`, `get_profile` (`ShardRepo`, `UserServiceImpl`, …).
- **Why it is wrong:** `UserDomain` is never constructed, so none of its methods can run, yet each one whose bare name is called on some other receiver counts as used. `callers UserDomain::get_user` itself answers 0 resolved sites, so the information is there. Expected: a type that is never constructed makes all its inherent methods dead; at least, when no site resolves to `<Type>::<method>`, a bare-name match on another receiver should not keep the method alive.
- **Waived meanwhile:** nothing (the module was deleted).
- **Resolution (0.1.100):** an inherent method of a type the tree never names, outside the type's own impls and `use` lines, is dead whatever other receivers call methods of the same name. The dead-code summary counts these rows. On KnowBr's current tree this newly reports `UserDomain`, `AuthDomain`, `RecommendationPushScheduler`, `SimulationRunner`, `OfferStrategy`/`PromotedContentStrategy` ("removed" per a comment in grpc_server.rs) and `AggregationType`, all named only in `pub use` lines. Test: `tests/fixtures/deadcode`.

### 2026-12-06 #10 — validation-drift: `if s.is_empty() { None } else { Some(..) }` counted as validation — KnowBr   [fixed in 0.1.100]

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
- **Resolution (0.1.100):** a bare `None` in an `if`/`else` counts as a guard only when that `if` is the fn's own return value (`return None` still counts anywhere). `let q = if s.is_empty() { None } else { Some(s) }` refuses nothing. All four rows are gone. Test: `tests/fixtures/validation`.

### 2026-12-06 #11 — validation-drift: siblings whose check is in the callee they delegate to, or that have nothing to check — KnowBr   [fixed in 0.1.100]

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
- **Resolution (0.1.100):** three changes. A fn that calls a validating fn is spared from the unchecked side: one in its own scope, or a name whose every fn in the tree validates (iterated, by name, BEST-EFFORT). It does not count as a checked sibling, so delegation adds no rows. Private helpers and public operations are never siblings. Reads (`get`/`list`/`count`/…) and writes are never siblings. Gone: `get_session`, both zone handlers, `get_zone_shard_repo`, both reward lists. Two rows remain, and both are the check working as designed rather than defects. `lock_single_wallet_cash` checks with `.ok_or_else(NotFound)`, which validation-drift deliberately does not count (it would make almost every fn "validating"; see `explain validation-drift`). `get_zone_member_count` is a `pub` read that checks nothing beside `pub` reads that check; that its callers authorize first is not visible in the source. Keep their waivers. Test: `tests/fixtures/validation`.

### 2026-12-06 #12 — error-swallows (.unwrap_or_else / .unwrap_or_default): an `Option` that means absence, defaulted, gates as a swallowed error — KnowBr   [fixed in 0.1.100]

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
- **Resolution (0.1.100):** the receiver counts as an `Option` after `?` (`.await?.unwrap_or_*`), after an earlier fallback in the same chain, when it is a parameter declared `Option<…>`, a field every declaration of which is `Option<…>`, or a call to a crate fn declared `-> Option<…>`; and a nullary fallback (`Uuid::now_v7`, `Utc::now`, `Self::defaults`) proves it too. All 17 sites are now benign. `zone_service/invitations.rs:404` has since been rewritten as `.ok().flatten()…unwrap_or_default()`; its `.ok()` is a real swallow and keeps its own row. Test: `tests/fixtures/swallows`.

### 2026-12-06 #13 — error-swallows (let-_): `let _ = expr?;` where `?` propagates the error — KnowBr   [fixed in 0.1.100]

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
- **Resolution (0.1.100):** `let _ = expr?;` is benign (`propagated`): the `?` sent the error on, and `let _` drops only the success value. Test: `tests/fixtures/swallows`.

### 2026-12-06 #14 — concepts (signature): `&self` getters and encoders on unrelated types clustered; crate-root and repository-root runs disagree — KnowBr   [fixed in 0.1.101]

- **Version:** unruster 0.1.99
- **Command:** `unruster audit --gating-only`, from `KnowBr/Screamer` for the first row, from the KnowBr root for the second
- **Rows:**
  - from `Screamer/`: `concepts	signature	0.70	3	channel	() -> Channel	src/client/authenticated.rs:208	client::authenticated::AuthenticatedClient::channel	duplicate	client::authenticated::AuthenticatedClient::global_channel src/client/authenticated.rs:213  client::internal::InternalClient::channel src/client/internal.rs:82`
  - from the KnowBr root: `concepts	signature	0.76	3	bytes	() -> Vec<u8>	Rust-Common/kbr-portal/src/id.rs:38	Rust-Common::kbr-portal::id::Id::to_bytes	duplicate	Rust-Server::types::composite_user_uuid::CompositeUserUuid::to_proto_bytes Rust-Server/src/types/composite_user_uuid.rs:52  Screamer::factories::learning::LearningAnswer::to_bytes Screamer/src/factories/learning.rs:280`
- **Code:**
  ```rust
  pub struct AuthenticatedClient { pub(crate) global_channel: Channel, pub(crate) shard_channel: Channel, /* token, ids */ }
  impl AuthenticatedClient {
      pub fn channel(&self) -> Channel { self.shard_channel.clone() }        // most RPCs
      pub fn global_channel(&self) -> Channel { self.global_channel.clone() } // auth RPCs
  }
  pub struct InternalClient { pub(crate) channel: Channel, api_key_base64: Option<String> }
  impl InternalClient { pub fn channel(&self) -> Channel { self.channel.clone() } }
  // second row: kbr_portal::Id::to_bytes (a portal id), Rust-Server CompositeUserUuid::to_proto_bytes,
  // Screamer LearningAnswer::to_bytes (the bytes a learning answer contributes to the hash chain)
  ```
- **Why it is wrong:** these are `&self` field accessors, each returning a clone of a different field (shard node, global node, internal port), on two unrelated client types; no caller is generic over them, so there is no "one interface" to declare once — a trait would exist only to silence the row. The row also appeared only after the dead `AuthenticatedClient::shard_channel()` (an exact copy of `channel()`) was deleted: with it present the cluster scored 0.66 with two members, so removing a duplicate raised a duplication finding. Expected: do not cluster `signature` cognates that are plain field getters (`&self` → `self.<field>.clone()`/`&self.<field>`) on different types or different fields; and deleting an exact clone should not move a cluster over the gate. The second row is the same shape across three crates: `(&self) -> Vec<u8>` encoders of three unrelated types, one per crate, with no common interface to extract. Also, the two runs disagree: from the repository root (the gate) the `channel` cluster is only `{global_channel, InternalClient::channel}` at 0.66, below the gate, so a waiver added for the crate-root row is reported there as "suppressing nothing — the comment now lies"; a crate cannot carry a waiver that is right for both runs. Expected: the same tree gives the same rows for a crate whether run from its root or from the repository root, at least for clusters whose members are all inside that crate.
- **Waived meanwhile:** nothing. The `channel` waiver was added for the crate-root run, then removed because the repository-root gate reports it as orphaned; the `bytes` row is anchored in `Rust-Common/kbr-portal/src/id.rs:38`, outside Screamer, and left to whoever owns that file.
- **Resolution (0.1.101):** two changes in `concepts --kind signature`. A field getter (body `self.<field>`, with at most `.clone()`/`.as_ref()`/…) is never a signature cognate. `Vec<u8>`/`&[u8]` join the scalar returns that make a `&self`-only method an accessor, so three unrelated types' `to_bytes(&self) -> Vec<u8>` no longer cluster. Both reported clusters are gone in both runs, so the crate-root and repository-root runs agree on them. The general point, that a cluster's members inside one crate should score the same from either root, is not addressed: a signature's rarity is measured over the scanned tree. Test: `tests/fixtures/concepts/client`.

### 2026-12-06 #15 — orphan files: a `.rs` file no `mod` declaration reaches is analysed as live code — KnowBr   [fixed in 0.1.101]

- **Version:** unruster 0.1.98
- **Command:** `unruster audit --gating-only`, from the KnowBr repository root
- **Row:** `clones	emit_quiz	0.88	8	59	Rust-Server/src/bin/seed_generator/packs/old_math_grade_08_data_analysis.rs:33	…` (and 20 more `clones`, 13 `near-clones` rows on the same files); `unruster dead-code` reports nothing in them
- **Code:** `Rust-Server/src/bin/seed_generator/packs/` held 103 `old_*.rs` files (63,400 lines) that `packs/mod.rs` does not declare, so rustc never compiled them. Smallest repro: a crate whose `src/lib.rs` is empty and a `src/stray.rs` with `fn a() { b() } fn b() {}` duplicated in `src/stray2.rs`: `clones` reports a()/b(), `dead-code` reports nothing.
- **Why it is wrong:** a miss and a misleading row. Files outside every crate's module tree are dead as a whole, yet `dead-code` is silent about them (their items are used inside the file) while `clones`/`near-clones` rank them as live duplication, so the repair the rows suggest (a shared helper) is wrong: the files had to be deleted. Expected: resolve the module tree from each target root (`lib.rs`, `main.rs`, `src/bin/*`, `[[bin]] path`, `#[path]`), report each unreachable `.rs` file once as dead (an `orphan-file` row under `dead-code`), and leave its items out of the other checks.
- **Waived meanwhile:** nothing (the files were deleted)
- **Resolution (0.1.101):** each crate's module tree is resolved from its `src/` target roots (`lib.rs`, `main.rs`, `bin/*.rs`, `bin/*/main.rs`, manifest `[lib]`/`[[bin]]` paths). It follows `mod` declarations read before cfg stripping, `#[path]`, `mod x;` inside macro bodies (`cfg_if!`) and `.rs` literals in macros (`include!`). A file no root reaches is reported once by `dead-code` (kind `file`, gating) and dropped from every other check. A crate is judged only when all its `src/` roots were scanned, so `--scope tests` and an `--exclude` that hides a root invent nothing. On this KnowBr checkout it finds 109 files: the 103 `packs/old_*.rs`, plus `Screamer/src/converter/{mod,parser,generator}.rs` and `Screamer/src/cli/convert.rs` (neither declared) and `Rust-Server/src/domain/user_interaction/{coach_anchors,registry}.rs` (not declared by its `mod.rs`). All six were checked by hand. KeelRoad, TorqStead, StoreBis, CodeBis, Foundry, KeyMoot, YappityYap, Snaggen, Augrym and twelve tool repositories report none. Test: `tests/fixtures/orphans`.

### 2026-12-06 #16 — error-swallows (.unwrap_or_else): a fallback that calls a `-> !` function (exits) scored as a substituting swallow — KnowBr   [fixed in 0.1.101]

- **Version:** unruster 0.1.99
- **Command:** `unruster audit --gating-only`, from the KnowBr repository root
- **Rows (9, the same three in each portal's `main`):**
  - `error-swallows	.unwrap_or_else	0.80	io	Argus::main	Argus/src/main.rs:59` (and `:77`; Chopper `:54` `:72`; Denarius `:55` `:73`)
  - `error-swallows	.unwrap_or_else	0.65	unknown	Argus::main	Argus/src/main.rs:100` (Chopper `:95`, Denarius `:96`)
- **Code:**
  ```rust
  /// Prints the error and exits; startup configuration problems are fatal.
  fn fail(message: &str) -> ! { eprintln!("argus: {message}"); std::process::exit(1) }

  let api_key = credentials.get(API_KEY_CREDENTIAL)
      .map(|secret| ApiKey::from_hex(secret.expose()))
      .unwrap_or_else(|| fail(&format!("credential `{API_KEY_CREDENTIAL}` not loaded")))
      .unwrap_or_else(|e| fail(&format!("credential `{API_KEY_CREDENTIAL}`: {e}")));   // 0.80
  let listener = TcpListener::bind(&addr).await
      .unwrap_or_else(|e| fail(&format!("bind {addr}: {e}")));                          // 0.80
  axum::serve(listener, app).with_graceful_shutdown(signal()).await
      .unwrap_or_else(|e| fail(&format!("serve: {e}")));                               // 0.65
  ```
  Smallest repro (a binary crate with the `fail` above):
  ```rust
  let a = std::fs::read_to_string("a").unwrap_or_else(|e| fail(&format!("read a: {e}"))); // 0.80 io
  let b = std::fs::read_to_string("b").unwrap_or_else(|_| fail("read b failed"));          // 0.60 io
  let c = std::fs::read_to_string("c").unwrap_or_else(|e| fail(&e.to_string()));           // 0.25 io, hidden
  ```
- **Why it is wrong:** nothing is swallowed and nothing is substituted: `fail` returns `!`, so the closure never yields a value; the error is printed (it is in the message) and the process exits 1. This is `.expect()` with a clean message instead of a panic, the shape the panics check asks for. Two defects: the closure's call to a crate-local `-> !` fn (or `std::process::exit`) is not recognised as diverging, and the error used inside `format!` arguments (`{e}` or `, e`) is not seen as consulted, while `fail(&e.to_string())` is. Expected: a fallback whose body diverges (`-> !` callee, `process::exit`, `panic!`, `unreachable!`) is not a swallow; and an error named in a `format!`/`write!` argument counts as consulted.
- **Waived meanwhile:** the line `--suggest-waivers` prints, above each of the nine sites, reason naming this report.
- **Resolution (0.1.101):** a `.unwrap_or_else` fallback that never yields a value is benign (`diverges`): a closure ending in a crate fn declared `-> !`, `process::exit`, `panic!`/`unreachable!`/`todo!`/`unimplemented!`, or such a fn passed by name. An error named inside a macro (`format!("… {e}")`, `format!("{}", e)`) now counts as consulted. The nine portal `main` sites are gone. Test: `tests/fixtures/swallows`.

### 2026-12-06 #17 — error-swallows (.ok / .unwrap_or_default): a Leptos `use_params` memo read (`params.get()`) scored as I/O — KnowBr   [fixed in 0.1.101]

- **Version:** unruster 0.1.99
- **Command:** `unruster audit --gating-only`, from the KnowBr repository root
- **Rows:**
  - `error-swallows	.unwrap_or_default	0.60	io	Chopper::app::InvitationPage	Chopper/src/app.rs:1466` and `.ok	0.55	io` on the same line
  - `error-swallows	.unwrap_or_default	0.60	io	Chopper::app::RewardDetailPage	Chopper/src/app.rs:2420` and `.ok	0.55	io` on the same line
- **Code:**
  ```rust
  #[derive(Params, Clone, Debug, PartialEq)]
  struct InviteParams { token: Option<String> }
  let params = use_params::<InviteParams>();              // Memo<Result<InviteParams, ParamsError>>
  let token = move || params.get().ok().and_then(|p| p.token).unwrap_or_default();
  ```
  Smallest repro: any local type with `fn get(&self) -> Result<T, E>`; `x.get().ok()…unwrap_or_default()` is `io` 0.55/0.60, while `"x".parse::<u8>().ok().unwrap_or_default()` is `decode` 0.25/0.30.
- **Why it is wrong:** `params.get()` reads a memo of the current route's parameters, already in memory; no I/O happens and nothing outside the process moved. Its `Err` (`ParamsError`) cannot even occur for a struct whose only field is `Option<String>` (absent → `None`, any text parses as `String`), and an absent token renders the page's "invalid invitation" state. The `io` effect comes from the method name `get`. Same root as #5 (TorqStead, `.read()` on a query map): the effect is guessed from the method name, not the receiver. Expected: classify the effect from the receiver's type; at least, do not treat `.get()`/`.read()`/`.with()` on a Leptos signal or memo (`use_params`, `use_query`, `Memo`, `RwSignal`) as I/O.
- **Waived meanwhile:** the lines `--suggest-waivers` prints, above `Chopper/src/app.rs:1466` and `:2420`, reason naming this report.
- **Resolution (0.1.101):** locals bound from a Leptos reactive constructor (`use_params`, `use_query(_map)`, `signal`, `create_*`, `Memo::new`, `RwSignal::new`, `Signal::derive`, `Resource::new`, …) are tracked per file, and `.get()`/`.read()`/`.with()` and their `_untracked`/`try_` forms on them are not an effect. `params.get().ok()…unwrap_or_default()` is now `unknown`, 0.40/0.45, below the gate. This also covers #5's `query.read()`. Test: `tests/fixtures/swallows`.

### 2026-12-06 #18 — concepts (signature): each Leptos app's `shell(LeptosOptions) -> impl IntoView` entry point reported as one concept declared three times — KnowBr   [fixed in 0.1.101]

- **Version:** unruster 0.1.99
- **Command:** `unruster audit --gating-only`, from the KnowBr repository root
- **Row:** `concepts	signature	0.78	3	shell	(LeptosOptions) -> impl IntoView	Argus/src/app.rs:16	Argus::app::shell	duplicate	Chopper::app::shell Chopper/src/app.rs:29  Denarius::app::shell Denarius/src/app.rs:16`
- **Code:**
  ```rust
  // in each of the three portal crates (separate binaries); the shared part is already
  // one declaration, kbr_portal::page::document
  #[cfg(feature = "ssr")]
  pub fn shell(options: LeptosOptions) -> impl IntoView {
      use kbr_portal::page::{document, ExternalSources, PageStyle};
      document(&options, PageStyle { stylesheet: "/pkg/argus.css", css: ARGUS_CSS, external: ExternalSources::None }, view! { <App/> })
  }
  // main.rs: .leptos_routes(&opts, routes, move || shell(opts.clone())).fallback(file_and_error_handler(shell))
  ```
- **Why it is wrong:** `shell` is the per-application entry point leptos_axum calls by shape (`leptos_routes` and `file_and_error_handler` take `Fn(LeptosOptions) -> IV`), one per binary like `main`, and each one names its own `App` and styles. The three bodies are different; what they share has been extracted. The signature was the framework's decision, the same reason `concepts` already skips trait-impl methods. Expected: do not cluster one function per crate whose signature is a framework entry shape (Leptos `shell`, `App`, `main`) across separate binary crates; or require the bodies, not only the signatures, to be cognate before reporting a cross-crate `signature` cluster.
- **Also, same root, `near-clones`:** `near-clones	shell	0.78	2	2	46	"/pkg/chopper.css"→"/pkg/denarius.css", CHOPPER_CSS→DENARIUS_CSS	Chopper/src/app.rs:31	Chopper::app::shell	Denarius/src/app.rs:18	Denarius::app::shell	free`. After the shared document was extracted, each `shell` is a single call whose only differences are its two arguments; there is nothing left to merge across two binaries. Expected: a near-clone pair whose bodies are one call to the same shared function, differing only in literal/const arguments, across separate binary crates, is not a finding.
- **Waived meanwhile:** the lines `--suggest-waivers` prints, above `Argus/src/app.rs:16` (concepts) and `Chopper/src/app.rs:31` (near-clones), reason naming this report.
- **Resolution (0.1.101):** a free fn `shell(LeptosOptions) -> impl IntoView` or `App() -> impl IntoView` is a framework entry point and never a signature cognate, like `main`. In near-clones, a body's identity now includes its crate when the two bodies sit in different crates: a pair whose every difference is each side naming its own fn or crate (`"/pkg/chopper.css"`, `CHOPPER_CSS`) is ranked down by 0.20, below the gate. On the current KnowBr checkout the two `shell` bodies still differ in an inline CSS string, so that pair keeps its 0.78 until the shared document lands there. Test: `tests/fixtures/concepts/portal_*`.

### 2026-12-06 #19 — concepts (struct-shape): a browser view model matched by primitive field types to server config and DB row structs — KnowBr   [fixed in 0.1.101]

- **Version:** unruster 0.1.99
- **Command:** `unruster audit --gating-only`, from the KnowBr repository root
- **Row:** `concepts	struct-shape	0.74	4	DashboardStats	{i32, i32, i32, i64}	Denarius/src/app.rs:119	Denarius::app::DashboardStats	duplicate	Rust-Server::config::server_config::LearningSection Rust-Server/src/config/server_config.rs:1034  Rust-Server::db::global_repo::types::CorporateSponsorDashboardCounts Rust-Server/src/db/global_repo/types.rs:296  Rust-Server::db::shard_repo::individual_sponsor::RelationshipRewardStats Rust-Server/src/db/shard_repo/individual_sponsor.rs:19`
- **Code:**
  ```rust
  // Denarius (Leptos portal): the payload of a #[server] fn, compiled into the WASM build too
  #[derive(Clone, Debug, Serialize, Deserialize)]
  pub struct DashboardStats { pub active_offers: i32, pub pending_claims: i32, pub total_claims_fulfilled: i32, pub total_points_redeemed: i64 }
  ```
- **Why it is wrong:** the four members share only a multiset of primitives. `LearningSection` is a server config section (unrelated numbers); `RelationshipRewardStats` is an individual-sponsor DB aggregate; `CorporateSponsorDashboardCounts` is the server's DB row behind the same dashboard, in another process. `DashboardStats` cannot be either server type nor the proto `GetCorporateSponsorDashboardResponse`: it crosses the Leptos server-function boundary into the hydrated WASM build, where neither Rust-Server's types nor the portal's generated proto code exist (they are `ssr`-only and not serde). A shape of four integers is not a concept. Expected: do not form `struct-shape` clusters from primitive-only field multisets (or require a shared field-name overlap, not just a shared name word with one member); and do not pair types across separate binaries/processes that are on opposite sides of a serialization boundary.
- **Waived meanwhile:** the line `--suggest-waivers` prints, above `Denarius/src/app.rs:119`, reason naming this report.
- **Resolution (0.1.101):** a struct-shape cluster whose fields are all primitives (scalars, `String`, `Option` of one) needs a field-name overlap of 0.5 however many fields it has. `{i32, i32, i32, i64}` with unrelated names no longer clusters. The serialization-boundary idea is not implemented. Test: `tests/fixtures/concepts/client`.

### 2026-12-06 #20 — validation-drift: an INSERT beside an UPDATE's `rows_affected() == 0` guard and siblings guarding a parameter it does not take — KnowBr   [fixed in 0.1.102]

- **Version:** unruster 0.1.100
- **Command:** `unruster audit --gating-only` (and `unruster validation-drift --min-score 0.70`), from the KnowBr repository root
- **Row:** `0.79	Rust-Server::db::shard_repo::images::ShardRepo::*display*	Rust-Server/src/db/shard_repo/images.rs:105	…::create_display_image_meta	(checked: update_display_image_meta create_display_image_binary upsert_display_image_binary)`
- **Code:** `Rust-Server/src/db/shard_repo/images.rs`
  ```rust
  pub async fn create_display_image_meta(&self, id: Option<Uuid>, owner_type: ImageOwnerType, owner_id: &Uuid,
      source_type: common::DisplayImageSourceType, text: Option<&str>, /* … colours, border … */) -> Result<Uuid, ServiceError> {
      let meta_id = id.unwrap_or_else(Uuid::now_v7);
      sqlx::query("INSERT INTO display_image_metas (…) VALUES (…)").bind(…).execute(&self.pool).await?;
      Ok(meta_id)
  }
  pub async fn update_display_image_meta(&self, meta_id: &Uuid, /* same fields */) -> Result<(), ServiceError> {
      let result = sqlx::query("UPDATE display_image_metas SET … WHERE id = $1 AND deleted_at IS NULL")….execute(&self.pool).await?;
      if result.rows_affected() == 0 { return Err(ServiceError::NotFound("Display image meta not found".into())); }
      Ok(())
  }
  pub async fn create_display_image_binary(&self, id: &Uuid, image_data: &[u8]) -> Result<(), ServiceError> {
      if image_data.is_empty() { return Err(ServiceError::invalid_argument("Image data cannot be empty")); }
      // INSERT …
  }
  // upsert_display_image_binary: the same image_data.is_empty() guard
  ```
- **Why it is wrong:** none of the three "checks" is one the flagged fn could have. `update_display_image_meta`'s guard tests the *result* of its own UPDATE (no row matched → NotFound); an INSERT has no such outcome. It is the same "not found after the query" decision that #11 notes is deliberately not counted when spelled `.ok_or_else(NotFound)`, here spelled as an `if … { return Err }`. The two binary fns guard `image_data`, a parameter `create_display_image_meta` does not take; its own inputs are typed (`ImageOwnerType`, `DisplayImageSourceType`, which every caller already got from `proto_source_type_to_enum(..)` -> `Option`) or optional strings with nothing to refuse. Expected: a guard whose condition reads only a value the fn produced from its own query (`rows_affected()`, a fetched row) is a post-condition and not input validation; and/or a sibling's guard counts against a fn only when it tests a parameter (by name or type) the fn also takes.
- **Waived meanwhile:** `// unruster: ok(validation-drift/create_display_image_meta) 2026-12-06 — …` above `Rust-Server/src/db/shard_repo/images.rs:105`, reason naming this report.
- **Resolution (0.1.102):** two rules. A guard whose condition reads the outcome of the fn's own write (`rows_affected()`, or a local bound from an `.execute(…)`/SQL write) is a post-condition and makes nobody checked. A sibling's check counts against a fn only when it tests a parameter the fn also takes, by name or by a type more specific than a primitive. A check whose input cannot be traced to a parameter still counts for every sibling, as before. `create_display_image_meta` is gone. Test: `tests/fixtures/validation` (`Images`).

### 2026-12-06 #21 — validation-drift: the summary says "audit gates at 0.55" while audit gates at 0.70 — KnowBr   [fixed in 0.1.102]

- **Version:** unruster 0.1.100
- **Command:** `unruster validation-drift --min-score 0.70 --suggest-waivers`, from the KnowBr repository root
- **Row:** `(1 unchecked sibling(s), 1 at score >= 0.70 (the tier `audit` gates on); 161 below --min-score 0.70 (audit gates at 0.55); …)`
- **Code:** any tree; KnowBr shows it with 12 rows between 0.55 and 0.69.
- **Why it is wrong:** the same line says both "0.70 (the tier `audit` gates on)" and "(audit gates at 0.55)". `unruster validation-drift --help` says `--min-score 0.70` is the tier audit gates on, and `unruster audit` heads the section "gating at score >= 0.70" and marks only the 0.79 row `!`. A reader who trusts the 0.55 figure takes the 12 rows between 0.55 and 0.69 for gating work. Expected: one threshold, the one audit uses, in every message.
- **Waived meanwhile:** nothing (a message defect).
- **Resolution (0.1.102):** the note now says both numbers: `(audit lists from 0.55 and gates at 0.70)`. Test: `validation_drift_names_both_audit_thresholds`.

### 2026-12-06 #22 — near-clones: repository methods whose one differing leaf is the whole SQL statement ranked as one-edit near-clones — KnowBr   [fixed in 0.1.102]

- **Version:** unruster 0.1.100
- **Command:** `unruster audit --gating-only` (and `unruster near-clones --min-score 0.75`), from the KnowBr repository root
- **Row:** 39 of KnowBr's gating `near-clones` rows, scores 0.75–0.85, all `diffs 1`, e.g. `near-clones	store_challenge_bonus_breakdown/update_session_status	0.80	1	8	43	r#" UPDATE zone_challenge_attempts SET challenge_bonus_breakdown = $2, updated_at = $3 WHERE id = $1 AND deleted_at IS NULL "#→r#" UPDATE content_generation_requests SET status = $2, updated_at = $3 WHERE id = $1 AND deleted_at IS NULL "#	Rust-Server/src/db/shard_repo/challenges.rs:778	…	Rust-Server/src/db/shard_repo/content_generation.rs:165	…	free`; likewise `add_user_role` (global `users_global` vs shard `users`), `exec_debit_points/exec_credit_points`, `release_points_atomic/consume_held_points`, `get_challenge_rules/get_learning_points_breakdown`, `increment_challenge_total_attempts/soft_delete_content_header_global`, …
- **Code:** the sqlx repository shape every method of `GlobalRepo`/`ShardRepo` has:
  ```rust
  pub async fn set_challenge_zone_event_id(&self, challenge_id: &Uuid, zone_event_id: &Uuid) -> Result<(), ServiceError> {
      let now = Utc::now();
      sqlx::query(r#"UPDATE zone_challenges SET zone_event_id = $2, updated_at = $3 WHERE id = $1 AND deleted_at IS NULL"#)
          .bind(challenge_id).bind(zone_event_id).bind(now)
          .execute(&self.pool).await?;
      Ok(())
  }
  pub async fn update_session_status(&self, session_id: &Uuid, status: enums::ContentCreationStatus) -> Result<(), ServiceError> {
      let now = Utc::now();
      sqlx::query(r#"UPDATE content_generation_requests SET status = $2, updated_at = $3 WHERE id = $1 AND deleted_at IS NULL"#)
          .bind(session_id).bind(status).bind(now)
          .execute(&self.pool).await?;
      Ok(())
  }
  ```
- **Why it is wrong:** the "one edit" is the entire statement: a different table, different columns, a different `WHERE`, in one string literal passed to `sqlx::query`/`query_as`. Everything else in the body is the sqlx call chain, which is the same in every repository method by construction (bind each parameter, execute or fetch, `?`). These are different jobs that share the driver's shape, not one body edited on one side; there is nothing to parameterize short of a generic `exec(sql, binds…)` that hides each query behind a string argument. The useful part of the check did work: reading every pair turned up two real divergences inside the SQL text (`update_user_global_avatar` without `AND deleted_at IS NULL`, `user_has_group_content_access` without `czp.deleted_at IS NULL`), which a diff of the statements' clauses would rank properly. Expected: when the only differing leaf is the SQL string given to `sqlx::query*` (or any string literal that is a whole statement), rank the pair below the gate, like #7's own-name rule; optionally compare the statements clause by clause and gate only when one side lacks a predicate the other has on the same table (`deleted_at IS NULL`, a status filter).
- **Waived meanwhile:** the line `--suggest-waivers` prints, above the first site of each row (39 rows in `Rust-Server/src/db/{global_repo,shard_repo}/*`, `Rust-Server/src/domain/wallet/mod.rs`), reason naming this report.

- **Also in Merquette** (2026-12-06, unruster 0.1.100): `near-clones	held/by_item	0.80	1	2	48	"SELECT {KIT_COLUMNS} WHERE b.product_id = $1 AND ($2::INT IS NULL OR v.number <= $2) ORDER BY v.number DESC LIMIT 1"→"SELECT {KIT_COLUMNS} WHERE b.product_id = $1 AND b.item_id = $2"	Server/Atelier/src/services/brand.rs:52	…::brand::held	Server/Atelier/src/services/brand.rs:84	…::brand::by_item	free`: two reads of a brand kit whose one differing leaf is the statement's `WHERE` (and the binds that go with it: an `Option<i32>` version number, an item's `Uuid`). Waived above `brand.rs:52` with the line `--suggest-waivers` prints, its reason naming this report.
- **Resolution (0.1.102):** a near-clone pair whose every difference is a whole SQL statement (one string literal against another, each starting `SELECT`/`INSERT`/`UPDATE`/`DELETE`/`WITH`/…) is ranked down by 0.20, like #7's own-name rule. It stays listed, so a predicate one statement has and the other lacks is still a reader's next minute. KnowBr's gating near-clones go from 74 to 29. Clause-by-clause comparison is not implemented. Test: a unit test in `near_clones.rs`.

### 2026-12-06 #23 — concepts (doc): one sentence on each layer of a delegation chain reported as one concept declared N times — KnowBr   [fixed in 0.1.102]

- **Version:** unruster 0.1.100
- **Command:** `unruster audit --gating-only`, from the KnowBr repository root
- **Rows:**
  - `concepts	doc	0.84	4	header	"get a content header by id"	Rust-Server/src/db/shard_repo/content.rs:286	…::ShardRepo::get_content_header	duplicate	…::ContentDomain::get_content_header Rust-Server/src/domain/content.rs:80  …::ContentManagementServiceImpl::get_content_header Rust-Server/src/services/content_service/mod.rs:104  Screamer::client::services::content::ContentService::get_header Screamer/src/client/services/content.rs:36`
  - `concepts	doc	0.76	3	session	"get a learning session by id"	Rust-Server/src/db/shard_repo/learning.rs:59	…::ShardRepo::get_learning_session	duplicate	…::LearningDomain::get_session …  …::LearningServiceImpl::get_learning_session …`
  - `concepts	doc	0.76	3	feedback	"record user feedback on a recommendation"	Rust-Server/src/domain/recommendation/mod.rs:105	…::RecommendationManager::record_feedback	duplicate	…::storage::record_feedback …  …::RecommendationServiceImpl::send_recommendation_feedback …`
- **Code:** a layered server: the gRPC handler calls the domain method, which calls the repository method (`ContentManagementServiceImpl::get_content_header` → `ContentDomain::get_content_header` (authorizes) → `ShardRepo::get_content_header` (SQL)); the Screamer contract-test client calls the RPC. Each layer's doc says what it does: "Get a content header by ID."
- **Why it is wrong:** the members are not competing declarations of one concept; each calls the next (resolved call edges `unruster callees` already has), and each does a different part of the job (transport, authorization, storage). Rewording three of four doc lines so they stop matching would be reshaping correct code to dodge the row. Expected: do not form a `doc` cluster whose members are linked by call edges (a calls b calls c), or whose only cross-crate member is a client of the RPC the server member implements; or rank such a cluster below the gate.
- **Waived meanwhile:** the line `--suggest-waivers` prints, above each row's first site, reason naming this report.
- **Resolution (0.1.102):** a `doc` or `signature` cluster whose members call one another down a chain (all but one called by another member, directly or through one intermediate fn) is not a concept declared N times. All three reported doc rows are gone. Test: `tests/fixtures/concepts2` (`repo`/`domain`/`service`).

### 2026-12-06 #24 — concepts (signature): one member listed twice in a cluster's `duplicate` column — KnowBr   [fixed in 0.1.102]

- **Version:** unruster 0.1.100
- **Command:** `unruster audit --gating-only`, from the KnowBr repository root
- **Row:** `concepts	signature	0.73	3	id	(&Uuid) -> Result<Option<Uuid>, ServiceError>	Rust-Server/src/db/shard_repo/challenges.rs:851	…::ShardRepo::get_attempt_learning_session_id	duplicate	…::users::ShardRepo::get_internal_id_by_public_id Rust-Server/src/db/shard_repo/users.rs:48  …::users::ShardRepo::get_internal_id_by_public_id Rust-Server/src/db/shard_repo/users.rs:48`
- **Code:** `Rust-Server/src/db/shard_repo/users.rs:48` declares `get_internal_id_by_public_id` once (`unruster show` finds one item).
- **Why it is wrong:** the cluster's `n` is 3 but it has two distinct members; the same item at the same `file:line` is counted twice, which also lifts the pair over the gate (a two-member cluster of two unrelated repository getters would otherwise be the #14 shape at a lower score). Expected: dedupe members by item (path + span) before counting `n` and scoring.
- **Waived meanwhile:** the row also has the #14 shape (unrelated repository methods); waived above `Rust-Server/src/db/shard_repo/challenges.rs:851` with the reason naming #14 and this report.
- **Resolution (0.1.102):** a name's words are counted once per member (`get_internal_id_by_public_id` spells `id` twice), in `concepts` and in `validation-drift` cohorts alike. The row is now a two-member pair at 0.66, below the gate. Test: `tests/fixtures/concepts/client` (`Users`/`Attempts`).

### 2026-12-06 #25 — near-clones: a 0.75 row gates in `audit` but `--min-score 0.75` drops it and `waivers` calls its waiver "below audit's thresholds" — KnowBr   [fixed in 0.1.102]

- **Version:** unruster 0.1.100
- **Command:** from the KnowBr repository root: `unruster audit --gating-only`; `unruster near-clones --min-score 0.75`; `unruster waivers --orphaned --include-below-audit`
- **Row:** `near-clones	is_member/is_admin	0.75	1	2	29	is_zone_member→is_zone_admin	Rust-Server/src/domain/zone.rs:353	Rust-Server::domain::zone::ZoneDomain::is_member	Rust-Server/src/domain/zone.rs:368	Rust-Server::domain::zone::ZoneDomain::is_admin	free`
- **Code:** `Rust-Server/src/domain/zone.rs:353` (`ZoneDomain::is_member` / `is_admin`, two one-call wrappers)
- **Why it is wrong:** three commands disagree about one row. Without a waiver, `audit --gating-only` lists it as gating (exit 1). `near-clones --min-score 0.75` — "the tier `audit` gates on", per its `--help` — does not list it (plain `near-clones` shows it at 0.75). With the `--suggest-waivers` line in place the audit is clean, yet `waivers --orphaned --include-below-audit` reports that waiver as orphaned, "suppress only findings below audit's thresholds", so a cleanup that trusts `waivers` removes it and the gate fails again. Probably a score just under 0.75 printed rounded, compared with `>=` in one place and `>` or unrounded in another. Expected: one comparison, on one value, in audit, `--min-score` and `waivers`.
- **Waived meanwhile:** the line `--suggest-waivers` prints, above `Rust-Server/src/domain/zone.rs:353` (the pair is two different access checks), reason naming this report.
- **Resolution (0.1.102):** every tiered check's score is rounded to the two decimals its rows print, at the source (`clones`, `near-clones`, `concepts`, `error-swallows`, `panics`, `validation-drift`, `divergence`, `arith-drift`, `builder-drift`, `config-drift`), so the gate, `--min-score` and `waivers` compare the value the row shows. `is_member/is_admin` is 0.75 everywhere: audit gates it, `--min-score 0.75` lists it, and its waiver earns.

### 2026-12-06 #26 — validation-drift: reads named by their noun (`schedule`, `version_on`, `current_version`) paired with the writes of the same record — KeelRoad   [fixed in 0.1.102]

- **Version:** unruster 0.1.100
- **Command:** `unruster audit --gating-only`, from the KeelRoad repository root (its `buildtools/check.sh`)
- **Row:** `validation-drift	0.79	Server::Bosun::domain::collect::dunning::*schedule*	Server/Bosun/src/domain/collect/dunning.rs:194	Server::Bosun::domain::collect::dunning::schedule	…::create_schedule  …::archive_schedule  …::schedule_for`, and four more of the same shape: `party::role::admitted_partner` (0.91, beside `update_partner`, `activate_partner`, `archive_partner`, `restore_partner`), `exp::rate::per_diem_on` (0.79, beside `update_per_diem`, `archive_per_diem`, `import_per_diem`), `mkt::sequence::current_version` and `mkt::sequence::version_on` (0.72, beside `create_version`, `update_version`, `delete_version`)
- **Code:** `Server/Bosun/src/domain/collect/dunning.rs:194`:
  ```rust
  pub(crate) async fn schedule(op: &mut Op, id: Uuid) -> Result<Schedule, ServiceError> {
      let r = sqlx::query("SELECT * FROM collect_schedules WHERE id = $1")
          .bind(id).fetch_optional(op.db()).await?
          .ok_or(ServiceError::NotFound("schedule"))?;
      // … SELECTs only, then Ok(Schedule { … })
  }
  ```
  `mkt/sequence.rs:133` `current_version(conn, sequence) -> Result<Option<Uuid>, _>` is one `SELECT … LIMIT 1`; `exp/rate.rs:399` `per_diem_on` likewise; `party/role.rs:1114` `admitted_partner` loads and then calls `admit(op, …)?`, the access check.
- **Why it is wrong:** each is a read beside the writes of the same record; a read takes an id and has nothing to refuse. 0.1.100's resolution of #11 made reads and writes never siblings, but it knows a read by its verb (`get`/`list`/`count`/…). KeelRoad names readers by the noun they return (`schedule`, `version_on`, `current_version`, `admitted_partner`, `per_diem_on`), so they still land in the writes' cohort as "the one that checks nothing". `admitted_partner` does check: `admit(..)?` is the access gate, though its own body is `op.admit(..).await`, which the narrow definition does not count. Expected: tell a read by what it does, not only by its name: a fn whose body runs only SELECTs (no INSERT/UPDATE/DELETE, no `op.record`) or that calls no write is a read; or treat a fn named by a bare noun (no verb word) as a read.
- **Waived meanwhile:** the five lines `unruster validation-drift --suggest-waivers` prints, above each fn, reason naming this report.
- **Resolution (0.1.102):** a fn is a read when its name leads with a read verb, when every SQL statement it spells is a `SELECT`, or, for an `async` fn with no write of its own, when it calls a read-named fn (`load_partner`) and nothing write-named. All five KeelRoad rows are gone (`admitted_partner` loads, then calls `admit`). Test: `tests/fixtures/validation` (`dunning::schedule`).

### 2026-12-06 #27 — uuid-not-v7: v4s whose randomness the code relies on, reached through a name or use the check does not follow — Snaggen   [fixed in 0.1.102]

- **Version:** unruster 0.1.100
- **Command:** `unruster audit --gating-only`, from the Snaggen repository root
- **Row:** four rows:
  ```
  uuid-not-v7	v4	Uuid::new_v4	token_id	Server::Warden::domain::auth::AuthDomain::issue_refresh	Server/Warden/src/domain/auth/mod.rs:277
  uuid-not-v7	v4	uuid::Uuid::new_v4	format! ← id	Server::Satchel::sng-stripe::StripeClient::create_payment_intent	Server/Satchel/sng-stripe/src/lib.rs:110
  uuid-not-v7	v4	Uuid::new_v4	jti	Server::Warden::jwt::JwtKeys::issue	Server/Warden/src/jwt.rs:57
  uuid-not-v7	v4	uuid::Uuid::new_v4	unique -> String	Server::Bloodhound::fixture::unique	Server/Bloodhound/src/fixture.rs:181
  ```
- **Code:**
  ```rust
  // 1. the id is the first half of the bearer token
  let token_id = Uuid::new_v4();
  let token = format!("{}.{}", token_id.simple(), hex(random_bytes));
  // 2. a dev-stub PaymentIntent id; the client secret is built from it
  let id = format!("pi_dev_{}", uuid::Uuid::new_v4().simple());
  return Ok(PaymentIntent { client_secret: format!("{id}_secret_dev"), id });
  // 3. the JWT ID claim, never stored
  let claims = Claims { sub, jti: Uuid::new_v4().to_string(), iat, exp };
  // 4. a 12-hex suffix: the first 12 hex digits of a v7 are its millisecond timestamp
  pub fn unique() -> String { uuid::Uuid::new_v4().simple().to_string()[..12].to_string() }
  ```
- **Why it is wrong:** the explain text exempts secrets by the name the value flows into, but stops at the first name.
  1. `token_id` flows on into `let token = format!(…)`, a secret name. The `id` rule keeps it flagged, yet it is half of the bearer token.
  2. The same: `id` flows into the field `client_secret`.
  3. `jti` is the JWT ID claim (RFC 7519 §4.1.7): it is written into a signed token and never inserted anywhere. That is the "never stored" case the explain text calls a verdict. A struct field named `jti` is common enough to know.
  4. The value is sliced to its first 12 hex digits (`[..12]` of `.simple()`/`.to_string()`). The recipe's fix, `now_v7()`, would make that prefix the timestamp and collide across parallel tests in the same millisecond. A v4 sliced to a prefix shorter than 13 hex digits needs its randomness up front. (Bloodhound is also a test-only crate: its `src/` is the harness its own `tests/` and a dev load-sim bin use. Production scope cannot tell; a way to mark a crate as test support would be welcome.)

  Expected: follow the value through `format!` and struct-literal fields into further names (1, 2); treat `jti` as never stored (3); do not flag a v4 whose string is sliced to a short prefix, or say in the row that v7 is wrong there (4).
- **Waived meanwhile:** the line `unruster audit --gating-only --suggest-waivers` prints, above each of the four sites, reason naming this report.
- **Resolution (0.1.102):** (1, 2) a v4 first bound under an id name is followed into what the same fn builds from it: a later `let`, struct field or assignment whose expression mentions it, `format!` captures included. If that name is a secret (`token`, `client_secret`), the v4 stays. (3) `jti` is never stored. (4) a v4 sliced to a prefix shorter than 13 hex digits (`…simple().to_string()[..12]`) is used for its randomness. All four Snaggen sites are gone (6 → 2 gating rows there). The playbook says so. Marking a crate as test support is not addressed here. Test: `tests/fixtures/uuid2`.

### 2026-12-06 #28 — concepts (signature): three steps of one command, each in its own module, called in sequence from one match arm — Weyzzer   [fixed in 0.1.102]

- **Version:** unruster 0.1.100
- **Command:** `unruster audit --gating-only`, from the Weyzzer repository root
- **Row:** `concepts	signature	0.78	3	create	(&Target, &Bundle) -> OpsResult	Ops/src/accounts.rs:20	Ops::accounts::create_dev_accounts	duplicate	Ops::modules::create_dev_modules Ops/src/modules.rs:86  Ops::streets::create_dev_streets Ops/src/streets.rs:227`
- **Code:** `Ops/src/main.rs:110-112`, a binary crate (weyzzer-ops):
  ```rust
  Cmd::DevAccounts => {
      accounts::create_dev_accounts(&target, &bundle).await?;
      modules::create_dev_modules(&target, &bundle).await?;
      streets::create_dev_streets(&target, &bundle).await
  }
  ```
  Each function seeds a different table set (accounts with credentials, plans and groups; modules with hashed claim secrets; streets read from OSM extracts) from its own part of the bundle, next to that module's import code.
- **Why it is wrong:** the shared signature is the command's context (the target database and the bundle every ops step reads), not one interface declared three times; the bodies have nothing in common, and there is no canonical declaration to converge on (a trait over three call sites run once, in order, would be ceremony). `pub` here is crate-wide only: weyzzer-ops is a binary. The `family` demotion does not apply because the steps live in three modules. Expected: demote a `signature` cluster whose members are all called, in sequence, from one function (a pipeline's steps), or whose members are `pub` only inside a binary crate and differ in body; or require cognate bodies before a cross-module `signature` cluster gates.
- **Waived meanwhile:** `// unruster: ok(concepts/signature:create) 2026-12-06 — three steps of dev-accounts, each seeding its own tables; the signature is the command's context — unruster FIELD_REPORTS 2026-12-06 #28`, above `Ops/src/accounts.rs:20`
- **Resolution (0.1.102):** a `signature` cluster whose members are all called from one other fn's body, the steps of one pipeline, is not one interface declared N times. The `create_dev_*` row is gone. Test: `tests/fixtures/concepts2` (`dev_accounts`).

### 2026-12-06 #29 — error-swallows (.unwrap_or_else): `lock().unwrap_or_else(PoisonError::into_inner)`, the idiom that recovers a poisoned lock — Sonzor   [fixed in 0.1.102]

- **Version:** unruster 0.1.100
- **Command:** `unruster audit --gating-only`, from the Sonzor repository root
- **Row:** `error-swallows	.unwrap_or_else	0.80	io	Server::Bandstand::emails::Emails::require	Server/Bandstand/src/emails.rs:53` (and the same at `:62`, in `Emails::known`)
- **Code:**
  ```rust
  self.found
      .lock()
      .unwrap_or_else(std::sync::PoisonError::into_inner)
      .insert(subject, Instant::now());
  ```
- **Why it is wrong:** `PoisonError::into_inner` is std's documented way to keep using a lock after a panic elsewhere poisoned it; the error carries nothing but the guard, and the panic that poisoned it was already reported by the panic hook. Nothing is swallowed: the code chose recovery over a second panic. The row scores it `io` too, though `Mutex::lock` does no I/O (as in #2's addendum). Sonzor already had two waivers for the same line inside a `locked` helper (`refill.rs`, `history.rs`). Expected: no row for `.lock()`/`.read()`/`.write()` followed by `.unwrap_or_else(PoisonError::into_inner)` (or `|e| e.into_inner()`), and never the `io` class for a lock.
- **Waived meanwhile:** the three copies are now one helper, `Server/Bandstand/src/locks.rs`, with `// unruster: ok(error-swallows/.unwrap_or_else) 2026-12-06 — a poisoned lock is recovered on purpose: each guarded map stays sound — unruster FIELD_REPORTS 2026-12-06 #29`
- **Resolution (0.1.102):** `.unwrap_or_else(PoisonError::into_inner)` (the recovery passed by name) is `error-used`, like `|e| e.into_inner()`. A zero-argument `lock()`/`read()`/`write()` (and `try_` forms) is never an effect. Both Sonzor rows are gone. Test: `tests/fixtures/swallows` (`Found::add`).

### 2026-12-06 #30 — error-swallows (.unwrap_or_default): `http::Uri::query()`, an `Option<&str>`, scored as I/O — Merquette   [fixed in 0.1.102]

- **Version:** unruster 0.1.100
- **Command:** `unruster audit --gating-only`, from the Merquette repository root
- **Row:** `error-swallows	.unwrap_or_default	0.60	io	Server::Atelier::keymoot::Gate::route	Server/Atelier/src/keymoot.rs:204`
- **Code:**
  ```rust
  pub async fn route(&self, request: Request<Body>) -> Response<Body> {
      let path = request.uri().path().to_owned();
      let query = request.uri().query().unwrap_or_default().to_owned();
  ```
- **Why it is wrong:** `Uri::query()` returns `Option<&str>`: `None` means the URL has no `?…` part, and `""` is exactly what the routes below want then. Nothing fails and no error exists to swallow. The effect `io` comes from the method's name, as if `query` were a database query (sqlx's `query(…)`), but the receiver is `http::Uri` and nothing is awaited. #12 (fixed in 0.1.100) covers an `Option` that means absence, but the name-based `io` effect still lifts this one to the gate. Expected: no row, or one below the gate, for `.unwrap_or_default()` on an `Option` from a synchronous accessor. Do not infer I/O from a method named `query` unless its receiver or path is a database client or the call is awaited.
- **Waived meanwhile:** the line `--suggest-waivers` prints, above `Server/Atelier/src/keymoot.rs:204`, its reason naming this report.
- **Resolution (0.1.102):** a zero-argument `get`/`query`/`load`/`fetch`/… is I/O only when the chain awaits or names an I/O receiver; `request.uri().query()` is an accessor. The row is gone. Test: `tests/fixtures/swallows` (`route`).

### 2026-12-06 #31 — error-swallows (.unwrap_or_default): an `Option` field read after `?` has already propagated the I/O error, scored as I/O — Merquette   [fixed in 0.1.102]

- **Version:** unruster 0.1.100
- **Command:** `unruster audit --gating-only`, from the Merquette repository root
- **Row:** `error-swallows	.unwrap_or_default	0.60	io	Server::Atelier::samples::Assistant::samples	Server/Atelier/src/samples.rs:165`
- **Code:**
  ```rust
  let said = estimate::answers(job.read().await?, product_id).await?.draft.and_then(|d| d.read).map(|r| crate::draft::said(&r)).unwrap_or_default();
  ```
- **Why it is wrong:** the awaited database read ends in `?`, so its error is propagated. What `.unwrap_or_default()` defaults is `Option<Draft>` and then the draft's `Option` `read` field: a product with no draft, or a draft that read no website, says nothing (`said` is empty). That is absence, not a swallowed error. The `io` effect seems to come from the call at the head of the chain, which was settled by `?` before the `Option` began. Expected: when the receiver of `.unwrap_or_default()` is an `Option` reached through `?` (here `.await?.draft.and_then(…).map(…)`), score the effect of the `Option` chain alone, below the gate. This is the case #12 fixed, reached through a `?`.
- **Waived meanwhile:** the line `--suggest-waivers` prints, above `Server/Atelier/src/samples.rs:165`, its reason naming this report.
- **Resolution (0.1.102):** a field read from the value `?` left (`….await?.draft…`) is an `Option`'s absence, not a swallowed error. The row is gone. Test: `tests/fixtures/swallows` (`said`).

### 2026-12-06 #32 — concepts (struct-shape): tonic service structs, one per generated service trait, reported as one concept declared N times — Merquette   [fixed in 0.1.102]

- **Version:** unruster 0.1.100
- **Command:** `unruster audit --gating-only`, from the Merquette repository root
- **Row:** three rows, verbatim:
  - `concepts	struct-shape	0.92	5	service	{PgPool, String, Tokens}	Server/Atelier/src/services/domain.rs:22	Server::Atelier::services::domain::DomainServiceImpl	duplicate	…::invitation::InvitationServiceImpl Server/Atelier/src/services/invitation.rs:219  …::remark::RemarkServiceImpl …:32  …::review::ReviewServiceImpl …:30  …::ticket::TicketServiceImpl …:33`
  - `concepts	struct-shape	0.80	3	service	{PgPool, Tokens, mq_secrets::AiConfig}	Server/Atelier/src/services/assist.rs:19	Server::Atelier::services::assist::AssistServiceImpl	duplicate	…::item::ItemServiceImpl …:31  …::scope::ScopeServiceImpl …:38`
  - `concepts	struct-shape	0.70	7	service	{PgPool, Tokens}	Server/Atelier/src/services/board.rs:28	Server::Atelier::services::board::BoardServiceImpl	taxonomy	…::brand::BrandServiceImpl  …::check::CheckServiceImpl  …::definition::DefinitionServiceImpl  …::estimate::EstimateServiceImpl  …::matrix::MatrixServiceImpl  …::notify::NotifyServiceImpl`
- **Code:**
  ```rust
  pub struct DomainServiceImpl { pub pool: PgPool, pub tokens: Tokens, /// `[domains] mode`: "stub" or "off".
      pub mode: String }
  pub struct InvitationServiceImpl { pub pool: PgPool, pub tokens: Tokens, pub app_url: String }
  #[tonic::async_trait] impl DomainService for DomainServiceImpl { … }
  #[tonic::async_trait] impl InvitationService for InvitationServiceImpl { … }
  ```
- **Why it is wrong:** each struct is the state of one gRPC service and implements its own trait generated by tonic from a different `.proto` service (28 such structs in Atelier). Every service needs the same handles, the pool and the token verifier, so their fields agree by construction. They are not one concept declared several times: one type cannot sensibly implement 28 generated traits whose method names collide, and a shared inner struct would only move `pool`/`tokens` one level down. The `{PgPool, String, Tokens}` row is weaker still: its `String` is `mode` in one struct and `app_url` in another, a different field. Expected: do not form struct-shape clusters from structs that each implement a different trait (generated or not) and share only the handles that trait's methods use. At the least, require the non-handle fields to share names (as 0.1.101 does for primitive-only shapes, #19).
- **Waived meanwhile:** the lines `--suggest-waivers` prints, above `services/domain.rs:22`, `services/assist.rs:19` and `services/board.rs:28`, their reason naming this report.
- **Resolution (0.1.102):** a `struct-shape` cluster whose members each implement trait methods no other member implements (one generated service trait each) is dropped. All three Merquette rows are gone. Members implementing the *same* trait still cluster. Test: `tests/fixtures/concepts2` (`svc_*`).

### 2026-12-06 #33 — concepts (newtype): two ids of unrelated things over `u64`, in different crates, gated as one concept — fleetpicket   [fixed in 0.1.102]

- **Version:** unruster 0.1.100
- **Command:** `unruster audit --gating-only`, from the fleetpicket repository root
- **Row:** `concepts	newtype	0.75	2	id	(u64)	crates/raft/src/types.rs:8	crates::raft::types::NodeId	duplicate	crates::sim::process::RequestId crates/sim/src/process.rs:18`
- **Code:**
  ```rust
  // crates/raft/src/types.rs: a member of a Raft group.
  #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
  pub struct NodeId(u64);

  // crates/sim/src/process.rs: the tag a simulated process puts on one of its
  // disk requests, to recognise the answer by.
  #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
  pub struct RequestId(pub u64);
  ```
- **Why it is wrong:** the two share the word `Id` and the inner `u64` and nothing else: one names a member of a group, the other a disk request of one process. Neither is ever converted to the other, no function takes both in the same role, and they live in different crates (the Raft core, and the test harness). Keeping two such counters from being passed for each other is the reason each is a newtype; "pick one declaration and convert the others to it" would remove exactly that. The recipe's own signal says a pair is a lead and three or more across modules is the gate (`n ≥ 3 across modules, all pub`), yet this pair scores 0.75 and gates. Expected: a newtype cluster whose only shared word is `Id` (or `Key`, `Index`, `No`: the words every identifier carries) needs more than two members, or some evidence the members stand for the same thing (a conversion between them, a function generic over both, the same module), before it reaches the gate. The same tree holds `Term(u64)`, `LogIndex(u64)` and `Epoch(u64)`, which are not reported, rightly.
- **A second point, about the waiver:** the key `--suggest-waivers` prints, `concepts/newtype:id:u64`, names the cluster and not its members. Once it is waived, a third `SomethingId(u64)` that really does duplicate `NodeId` joins a waived cluster and is not reported. Expected: a key that names the members waived, so that a new member reopens the row.
- **Waived meanwhile:** `// unruster: ok(concepts/newtype:id:u64) 2026-12-06 — unruster FIELD_REPORTS 2026-12-06 #33`, above `crates/raft/src/types.rs:8`.
- **Resolution (0.1.102):** a `newtype` pair sharing only a generic identifier word (`Id`, `Key`, `Index`, `No`, …) across modules is ranked down by 0.20: 0.75 → 0.55, listed, below the gate. On the current fleetpicket tree the cluster has grown to three members (`core::world::RequestId`, `raft::node::WriteId`, `raft::types::NodeId`) and gates at 0.90. That follows the rule this report proposed (more than two members is evidence); if those three are unrelated too, the generic-word rule needs to go further. The waiver key that names members is not addressed. Test: `tests/fixtures/concepts2` (`NodeId`/`RequestId`).

### 2026-12-06 #34 — error-swallows (miss): `let Ok(x) = … else { continue };` discards the error like `if let Ok`, unreported — typescripter   [fixed in 0.1.102]

- **Version:** unruster 0.1.100
- **Command:** `unruster error-swallows`, from `~/projects/typescripter`
- **Row:** none for `src/discover.rs:272`. The same discard written as `if let Ok(text) = std::fs::read_to_string(&abs) { … }` a few lines above was reported: `error-swallows	if-let-ok	0.55	io	discover::walk	src/discover.rs:264` (gating).
- **Code:**
  ```rust
  for abs in paths {
      let Ok(text) = std::fs::read_to_string(&abs) else {
          continue;
      };
      sources.push(text);
  }
  ```
- **Why it is wrong:** a let-else on `Ok(..)` whose `else` only `continue`s (or `return`s/`break`s without using the error) drops the `Err` exactly as `if let Ok(..) { … }` does: an unreadable or non-UTF-8 file vanishes with no trace. The if-let form is scored 0.55 and gates; the let-else form is invisible, so rewriting the first into the second silences the check. Expected: let-else on `Ok`/`Some(…)` of a `Result` with a diverging `else` that ignores the error is scored like `if-let-ok`.
- **Waived meanwhile:** nothing (a miss carries nothing). typescripter's own swallow at line 264 was fixed instead; line 272 stays as is until the check exists.
- **Resolution (0.1.102):** `let Ok(x) = … else { … }` is a new kind, `let-else-ok`, scored like `if-let-ok`. An `else` that does anything before it leaves (logs, notes, records a refusal) is benign (`handled-else`); a bare `else { continue }` is not. typescripter's `src/discover.rs:272` is now reported. This is a miss fixed, so gates gain rows on upgrade: FleetCptn 7, Merquette 4, YappityYap 4, Augrym 2, CodeBis 2, typescripter 2, TorqStead 1. unruster's own tree had 13, of which three handle their `else` and ten carry waivers. Test: `tests/fixtures/swallows` (`gather`).

### 2026-12-06 #35 — validation-drift: fee-schedule lookups paired with the ledger writes that share the word `fee` — KnowBr   [fixed in 0.1.102]

- **Version:** unruster 0.1.101
- **Command:** `unruster audit --gating-only`, from the KnowBr repository root
- **Row:** `validation-drift	0.72	Rust-Server::domain::payment::PaymentDomain::*fee*	Rust-Server/src/domain/payment/mod.rs:121	Rust-Server::domain::payment::PaymentDomain::effective_cash_transfer_fee_bps	Rust-Server::domain::payment::PaymentDomain::record_stripe_fee  Rust-Server::domain::payment::PaymentDomain::record_platform_fee  Rust-Server::domain::payment::PaymentDomain::refund_platform_fee`, and the same for `calculate_withdrawal_fee` at `mod.rs:140` (both gating)
- **Code:** `Rust-Server/src/domain/payment/mod.rs`
  ```rust
  impl PaymentDomain {
      /// The wallet's override, else the central default.
      pub fn effective_cash_transfer_fee_bps(&self, wallet: &UserWalletInfo) -> i32 {
          wallet.cash_transfer_fee_basis_points
              .unwrap_or(self.platform_fees.user_cash_transfer_fee_basis_points)
      }
      pub fn calculate_withdrawal_fee(&self, amount_units: i64, speed: PayoutSpeed) -> i64 {
          match speed {
              PayoutSpeed::Instant => calculate_fee(amount_units, self.platform_fees.ach_instant_fee_basis_points),
              _ => self.platform_fees.ach_standard_fee_fixed_units as i64,
          }
      }
      // record_stripe_fee / record_platform_fee / refund_platform_fee: async ledger writes
      // that guard their amount (`if amount <= 0 { return Err(..) }`) before writing.
  }
  ```
- **Why it is wrong:** the cohort is two jobs that share the word `fee`: three ledger writes, which decide what amount they accept, and pure reads of the fee schedule, which take no amount to accept (the getter) or compute from an amount every caller has already checked (`get_withdrawal_fee_estimate` and `initiate_withdrawal` refuse a non-positive or below-minimum amount first; `calculate_fee` clamps at 0). The explain text says an even split is two jobs and does not gate; this was a 3/3 split until a third unchecked lookup, `effective_conversion_fee_bps`, was deleted as dead code, and the same two functions then started gating at 3/2. Deleting dead code should not turn correct siblings into findings. Expected: a sync, `&self`-only read of a config struct (no `Result`, no I/O) is not compared with async `Result`-returning writes, or the cohort word needs more than a shared noun when the members' shapes differ this much (see also #20 and #26).
- **Waived meanwhile:** `// unruster: ok(validation-drift/effective_cash_transfer_fee_bps) 2026-12-06 — unruster FIELD_REPORTS 2026-12-06 #35` above `Rust-Server/src/domain/payment/mod.rs:121`, and `// unruster: ok(validation-drift/calculate_withdrawal_fee) 2026-12-06 — unruster FIELD_REPORTS 2026-12-06 #35` above `mod.rs:140`.
- **Resolution (0.1.102):** validation-drift cohorts no longer pair a fn with no failure channel (sync, returning neither `Result` nor `Option`) with fns that refuse through one. `effective_cash_transfer_fee_bps` and `calculate_withdrawal_fee` are gone. Whether a word is a naming convention (six or more members, demoted) is now measured over every fn in the scope carrying it, before the read/write, visibility and fallibility splits, so deleting dead code or splitting a cohort cannot lift its rows over the gate. Test: `tests/fixtures/validation` (`Payments`).

### 2026-12-07 #36 — error-swallows (let-else-ok): a pure workspace fn named `read` scored as io — Merquette   [fixed in 0.1.103]

- **Version:** unruster 0.1.102
- **Command:** `unruster audit --gating-only`, from the Merquette repository root
- **Row:** `error-swallows	let-else-ok	0.55	io	Server::Atelier::services::scope::start::chosen	Server/Atelier/src/services/scope/start.rs:39`
- **Code:** `Server/Atelier/src/services/scope/start.rs:39`, the callee in `Server/Etabli/mq-estimate/src/starts.rs:2675`
  ```rust
  // mq-estimate: a message already in hand, checked against a const table. No io.
  pub fn read(start: &pb::Start) -> Result<Read, String> { … }

  // atelier
  pub(crate) fn chosen(start: &startpb::Start) -> Vec<&'static str> {
      let Ok(r) = starts::read(start) else {
          return Vec::new();
      };
      …
  }
  ```
- **Why it is wrong:** the effect column says `io`, which is what puts the row at the gate (0.55). `starts::read` is a workspace fn that unruster parses: it takes a `&pb::Start`, is not `async`, and calls nothing that reads a file, a socket or a database; it validates a decoded message against a table, so the discard is the `decode` class, below the gate. The class seems to come from the callee's name (`read`) alone. The same file's `platform`, one item above, discards the same Result as `starts::Picked::of(start).ok()` and is not reported. A callee that resolves to a workspace fn should take its effect from that fn's body (or at least from its signature: sync, `&T -> Result<_, String>`), and the name only when it does not resolve.
- **Waived meanwhile:** `// unruster: ok(error-swallows/let-else-ok) 2026-12-07 — unruster FIELD_REPORTS 2026-12-07 #36` above `Server/Atelier/src/services/scope/start.rs:39`. The three other `let-else-ok` rows 0.1.102 brought to Merquette (two fetches in `brand.rs`, a `read_dir` in `mq-tsgen`) were real and are fixed there: each now says what failed.
- **Resolution (0.1.103):** a path call that resolves to a workspace fn is classified by that fn, not by its name. error-swallows builds an index of the workspace fns proved pure (sync, a body, no parameter typed as a path, pool, client, socket…, and nothing in the body that awaits, reaches an I/O root, names an unambiguous I/O or mutation verb, or calls a workspace fn that is not pure in turn), keyed by owner and name (`starts::read`) with `use` lines applied; a call naming only pure declarations is `decode`. Anything not proved pure keeps the name's class, so a workspace `read` that reaches the disk through a helper, or is async, still gates. Tests: `tests/fixtures/swallows` (`chosen` is decode at 0.25; `shown` and `fetched` stay io at 0.55), `pure_fns::tests`.

### 2026-12-07 #37 — near-clones: two service constructors whose only delta is the domain type they build — KnowBr   [fixed in 0.1.106]

- **Version:** unruster 0.1.102
- **Command:** `unruster audit --gating-only`, from `~/projects/KnowBr/Rust-Server`
- **Row:** `near-clones	new	0.87	1	2	24	ActivityDomain→DailyLearnDomain	src/services/activity_service.rs:40	services::activity_service::ActivityServiceImpl::new	src/services/daily_learn_service.rs:29	services::daily_learn_service::DailyLearnServiceImpl::new	free`
- **Code:**
  ```rust
  pub fn new(settings: Arc<Settings>, repo: Repo, blocklist: Arc<TokenBlocklist>) -> Self {
      let activity_domain = ActivityDomain::new(repo.clone());
      Self { settings, repo, blocklist, activity_domain }
  }
  // and, on another type:
  pub fn new(settings: Arc<Settings>, repo: Repo, blocklist: Arc<TokenBlocklist>) -> Self {
      let domain = DailyLearnDomain::new(repo.clone());
      Self { settings, repo, blocklist, domain }
  }
  ```
- **Why it is wrong:** two `new` constructors of different structs, each building its own domain type and moving its arguments into `Self`. The delta (`ActivityDomain→DailyLearnDomain`) is the whole point of each body, not drift between copies; there is nothing to extract short of a macro or a generic that would be worse. A constructor that only builds a field and returns `Self { … }` (field-init shorthand) should not count as a clone, or at least a type-name-only delta in such a body should not gate.
- **Waived meanwhile:** `// unruster: ok(near-clones/new) 2026-12-07 — unruster FIELD_REPORTS 2026-12-07 #37`, above `Rust-Server/src/services/activity_service.rs:40` (KnowBr)
- **Resolution (0.1.106):** near-clones ranks a short body (under 40 tokens) whose every differing leaf is a name it uses once down by 0.20, like a self-named pair: `ActivityService::new`/`LearnService::new` lists at 0.67, not gated; a changed literal, or drift in a substantial body, still gates. Test: `a_per_rpc_wrapper_pair_ranks_below_the_gate_and_drift_still_gates`.

### 2026-12-07 #38 — audit / show: a row names a nested fn by a path `show` cannot resolve — FleetCptn   [fixed in 0.1.106]

- **Version:** unruster 0.1.102
- **Command:** `unruster audit --gating-only`, then `unruster show secrets::DirStore::walk`, both from `FleetCptn/vpsmanager`
- **Row:** `error-swallows	let-else-ok	0.55	io	secrets::DirStore::walk	src/secrets.rs:437`; then `show` answers "note: no item named secrets::DirStore::walk — but DirStore is a struct … Did you mean:" and lists the impl's methods, without `names_under`, and exits 2.
- **Code:**
  ```rust
  impl DirStore {
      pub fn names_under(root: &Path) -> Result<Vec<String>> {
          fn walk(dir: &Path, rel: &str, out: &mut Vec<String>) -> Result<()> {
              let Ok(entries) = fs::read_dir(dir) else { return Ok(()); };
              /* … */
              Ok(())
          }
          /* … */
      }
  }
  ```
- **Why it is wrong:** the row's item path drops the enclosing method (`walk` lives in `DirStore::names_under`), and the path it prints is not one `show` accepts, so the natural next step after an audit row (`show <the row's item>`) fails. The row should name `secrets::DirStore::names_under::walk` (or similar), and `show` should resolve whatever path audit prints, nested fns included. The row itself was right: the swallow was real and was fixed in vpsmanager.
- **Waived meanwhile:** nothing (a message defect, not a false positive)
- **Resolution (0.1.106):** a row names a fn nested in another fn through it (`secrets::DirStore::names_under::walk`), only across fns with no `mod`/`impl` opened in between, and `show` resolves that path by finding the nested fn in the body of the item its prefix names. Test: `a_nested_fn_is_named_through_its_fn_and_show_resolves_it`.

### 2026-12-07 #39 — waivers --orphaned: a waiver whose field report is fixed is held back as "below audit's thresholds" — Merquette   [fixed in 0.1.104]

- **Version:** unruster 0.1.103 (built, `target/release/unruster`)
- **Command:** `unruster waivers --orphaned`, from the Merquette repository root
- **Row:** not listed. The summary says `12 waiver(s) suppress only findings below audit's thresholds and are not listed — the reason still holds and --remove skips them`; `unruster waivers` shows the one in question as `0d	error-swallows	let-else-ok	site	40-42	0	1	Server/Atelier/src/services/scope/start.rs:39	unruster FIELD_REPORTS 2026-12-07 #36`
- **Code:** `Server/Atelier/src/services/scope/start.rs:39`
  ```rust
  // unruster: ok(error-swallows/let-else-ok) 2026-12-07 — unruster FIELD_REPORTS 2026-12-07 #36
  let Ok(r) = starts::read(start) else {
      return Vec::new();
  };
  ```
- **Why it is wrong:** the waiver was added for a false positive that #36 fixed in 0.1.103: the row it waived now reads `decode 0.25`, below the gate, so it suppresses 0 at the gate and 1 below. `--orphaned` holds back every waiver that still suppresses something below the gate, because "the reason still holds" (`suppress.rs`, `matches_tiered`). For a waiver whose reason is `<tool> FIELD_REPORTS <date> #<n>`, the reason was "unruster is wrong here", and once the fix lands it no longer holds. The fleet rule (`~/.claude/CLAUDE.md` "Quality gates", step 3) says `waivers --orphaned` lists such a waiver once the fix lands; here nothing tells the repository to take it out, and `--remove` skips it. `--orphaned --include-below-audit` does list it, but alongside every other below-threshold waiver whose reason does still hold. Expected: a waiver that suppresses nothing at or above the gate and whose reason names a field report is listed by `--orphaned` and taken by `--remove`, whatever it still suppresses below the gate. Optionally, a reason naming an entry this repository's FIELD_REPORTS.md marks `[fixed in …]` is listed whatever its hits.
- **Waived meanwhile:** nothing; Merquette takes the waiver out by hand once 0.1.103 is installed.
- **Resolution (0.1.104):** a waiver whose reason cites a field report (`FIELD_REPORTS`, a date and `#<n>`) and that hides nothing at audit's gate is *outlived*: `waivers --orphaned` lists it without `--include-below-audit`, `--remove` takes it, the summary counts it as `outlived a field report` with a note saying the cleanup command, and audit's digest names it apart from the below-threshold waivers whose reason still holds. A waiver whose reason is a judgment about the code is held back as before. Tests: `orphaned_lists_and_remove_takes_a_waiver_whose_field_report_is_fixed`, `suppress::tests::a_reason_cites_a_field_report_only_with_its_date_and_number`.

### 2026-12-07 #40 — error-swallows (let-else-ok): a `HashMap::get` in the call's arguments makes the discarded call `io` — KeyMoot   [fixed in 0.1.104]

- **Version:** unruster 0.1.102
- **Command:** `unruster audit --gating-only`, from the KeyMoot repository root
- **Row:** `error-swallows	let-else-ok	0.55	io	Server::Steward::identity_page	Server/Steward/src/main.rs:361`
- **Code:** `Server/Steward/src/main.rs:361`; reproduced in a fresh crate:
  ```rust
  pub fn bearer(message: String, token: &str) -> Result<Request, String> { … } // no I/O

  pub fn plain(token: &str) -> Option<Request> {
      let Ok(request) = bearer("x".to_owned(), token) else { return None; };   // let-else-ok 0.40 unknown
      Some(request)
  }
  pub fn with_map_get(q: &HashMap<String, String>, token: &str) -> Option<Request> {
      let Ok(request) = bearer(q.get("why").cloned().unwrap_or_default(), token) else { return None; }; // let-else-ok 0.55 io
      Some(request)
  }
  ```
- **Why it is wrong:** the `Result` discarded is `bearer`'s (a header value that does not parse: the session token is bad, so the page sends the staff member to sign in again). The effect class should come from the call whose `Result` is matched, not from a call nested in its arguments: `q.get("why")` is a `HashMap<String, String>` lookup returning an `Option`, and the argument is fully evaluated before `bearer` runs. In KeyMoot the same `let Ok(request) = moothall::bearer(…, &token) else { return go("/signin", …) }` sits at lines 412, 452, 527 and 752 and reads `0.40 unknown`; only 361, whose argument holds `q.get("why")`, gates. Expected: the class of the outermost call (the one producing the matched `Result`), so 361 reads like its siblings.
- **Waived meanwhile:** `// unruster: ok(error-swallows/let-else-ok) 2026-12-07 — the bad token is handled: back to sign-in, as at the four sibling call sites — unruster FIELD_REPORTS 2026-12-07 #40`, above `Server/Steward/src/main.rs:361` (KeyMoot)
- **Resolution (0.1.104):** the effect classifier no longer walks into call arguments unless the swallowed expression awaits: a sync call's arguments are values computed before it runs, so they are not what failed. An awaited chain still reads its arguments, where a future can carry the effect (`timeout(d, client.get(u).send()).await`). Test: `tests/fixtures/swallows` (`bearer_with_map_get` reads as `plain_bearer`).

### 2026-12-07 #41 — error-swallows (.unwrap_or_else): a local closure fallback is no longer nullary when a parameter of the same name exists in the file — TorqStead   [fixed in 0.1.104]

- **Version:** unruster 0.1.102
- **Command:** `unruster audit --gating-only`, from the TorqStead repository root
- **Row:** `error-swallows	.unwrap_or_else	0.65	unknown	Server::Showroom::app::DayStepper	Server/Showroom/src/app.rs:677`
- **Code:** `Server/Showroom/src/app.rs:677` (`DayStepper` takes `value: Signal<String>` and shadows it with `let value = move || value.try_get().unwrap_or_default();`). Reproduced in a fresh crate:
  ```rust
  fn shift_day(iso: &str, days: i64) -> Option<String> { let n: i64 = iso.parse().ok()?; Some((n + days).to_string()) }

  pub fn local(day: String, min: String) -> String {
      let value = move || day.clone();
      let prev = move || shift_day(&value(), -1).filter(|p| *p >= min);
      prev().unwrap_or_else(value)            // alone in the file: 0.25, benign (option-default)
  }
  pub fn shadows_param(value: String, min: String) -> String {
      let value = move || value.clone();
      let prev = move || shift_day(&value(), -1).filter(|p| *p >= min);
      prev().unwrap_or_else(value)            // 0.65 unknown, gating
  }
  ```
  With `shadows_param` added to the file, `local` gates too (0.65), though nothing in it changed.
- **Why it is wrong:** #6's resolution reads a fallback passed by name as nullary when it is a local `let value = move || …`, so the receiver must be an `Option`. That lookup seems to be by name across the file: one parameter called `value` anywhere (here the very parameter the closure shadows) makes the name ambiguous, and every such fallback in the file falls back to `unknown` + substitutes. The binding in scope at the call is the `let` closure, which takes no arguments. Expected: resolve the fallback name in the enclosing fn's scope, latest binding first (a `let` shadows a parameter), so both sites read as `option-default`.
- **Waived meanwhile:** `// unruster: ok(error-swallows/.unwrap_or_else) 2026-12-07 — prev() is an Option (shift_day's, filtered); staying on the shown day is the stepper's answer to no earlier day — unruster FIELD_REPORTS 2026-12-07 #41`, above `Server/Showroom/src/app.rs:677` (TorqStead)
- **Resolution (0.1.104):** a fallback passed by name is resolved in the innermost enclosing fn, to the latest binding (parameter or `let`) before the use, rather than file-wide with every name bound two ways dropped. Block scopes and closure parameters are not tracked (BEST-EFFORT). Test: `tests/fixtures/swallows` (`stepped_local`, `stepped_shadowing` are benign Option defaults).

### 2026-12-07 #42 — error-swallows (.unwrap_or_else): a fallback closure that destructures the error tuple, `|(r, _)| r`, is not "built from the error" — KeelRoad   [fixed in 0.1.105]

- **Version:** unruster 0.1.104 (0.1.102 did not gate on this site)
- **Command:** `unruster audit --gating-only`, from the KeelRoad repository root
- **Row:** `error-swallows	.unwrap_or_else	0.65	unknown	Server::Quay::i18n::bundle	Server/Quay/src/i18n.rs:18`
- **Code:** `Server/Quay/src/i18n.rs:18`; reproduced in a fresh crate:
  ```rust
  pub fn try_new(s: String) -> Result<Res, (Res, Vec<String>)> { … }   // fluent's FluentResource::try_new shape
  pub fn tuple_pattern(s: String) -> Res { try_new(s).unwrap_or_else(|(r, _)| r) }  // .unwrap_or_else 0.50 decode, substitutes
  pub fn field_access(s: String) -> Res { try_new(s).unwrap_or_else(|e| e.0) }      // 0.25, benign: built from the error
  ```
- **Why it is wrong:** both closures build the fallback from the error value; only the spelling differs (a tuple pattern in the closure's parameter vs a field access in its body). The "fallback built from the error" rule should count a closure whose parameter is a pattern binding part of the error, and whose result is one of those bindings. In KeelRoad the dropped part (fluent's parser errors) is checked by a test (`i18n.rs:58` asserts `FluentResource::try_new(EN)` is ok), and the same line read as benign under 0.1.102.
- **Waived meanwhile:** `// unruster: ok(error-swallows/.unwrap_or_else) 2026-12-07 — the fallback is the resource fluent parsed despite errors, and a test asserts the catalog parses — unruster FIELD_REPORTS 2026-12-07 #42`, above `Server/Quay/src/i18n.rs:18` (KeelRoad)
- **Resolution (0.1.105):** a fallback closure counts as built from the error when its parameter binds any name — a plain `|e|`, a typed `|e: E|`, or a pattern taking the error apart like `|(r, _)|` — that the body uses. Why 0.1.104 gated where 0.1.102 did not: #40 stopped reading `try_new`'s arguments, whose conversion verb had made the chain `decode`; with the effect `unknown`, the substitution term lifted the row to 0.65. Test: `tests/fixtures/swallows` (`parsed_by_pattern`, `parsed_by_field` are benign).

### 2026-12-07 #43 — waivers --orphaned: a waiver whose finding is gone is called "mis-keyed" because another, correctly keyed waiver's finding sits on the same lines — KeelRoad   [fixed in 0.1.105]

- **Version:** unruster 0.1.102 (same with 0.1.104)
- **Command:** `unruster waivers --orphaned --remove`, from the KeelRoad repository root
- **Row:** `(note: not removed — Server/Bosun/src/domain/collect/processor/mod.rs:38 — its key matches nothing, but concepts reports doc:makes_one_call_through_the_account_s_provider on its lines: fix the key rather than delete the judgment)`, and the same for `Server/Bosun/src/domain/exp/mod.rs:219` (`signature:name` vs `doc:a_status_s_name_in_a_message_submitted`)
- **Code:**
  ```rust
  /// Makes one call through the account's provider.
  // unruster: ok(concepts/doc:makes_one_call_through_the_account_s_provider) 2026-10-03 — …
  // unruster: ok(concepts/signature:call) 2026-10-03 — …
  pub(crate) async fn call(
  ```
- **Why it is wrong:** the `signature:call` finding is gone (the concepts fixes of 0.1.101–0.1.102), so that waiver suppresses nothing. The `doc:` finding on the same lines is already suppressed by the waiver right above it, with its exact key. "Fix the key" would make two waivers for one finding, and `--remove` leaves the dead one in place. Expected: a finding already matched by another waiver is not offered as the "intended" target of a waiver that matches nothing. Then the dead waiver is plain orphaned, and `--remove` takes it.
- **Waived meanwhile:** nothing; the two dead `signature:` waivers were taken out of KeelRoad by hand.
- **Resolution (0.1.105):** a finding is recorded as a waiver's near key (the evidence for "mis-keyed") only when no waiver covering its lines matches it by its exact key. A waiver whose finding is gone, sitting beside one that claims the remaining finding, is now plain dead: `--orphaned` lists it and `--remove` takes it. Test: `a_finding_another_waiver_claims_does_not_make_a_dead_waiver_mis_keyed`.

### 2026-12-07 #44 — panics (.expect, decode): a `usize::try_from` of a struct field, or of an entry's index, is not demoted to `decode(in-process)` — fleetpicket   [fixed in 0.1.106]

- **Version:** unruster 0.1.104
- **Command:** `unruster audit --gating-only`, from the fleetpicket repository root
- **Row:** three rows, the first demoted correctly and shown for contrast:
  ```
  .expect	0.35	decode(in-process)	crates::differential::oracle::Oracle::new	crates/differential/src/oracle.rs:86
  panics	.expect	0.55	decode	crates::differential::oracle::Oracle::new	crates/differential/src/oracle.rs:89
  panics	.expect	0.55	decode	crates::differential::oracle::Oracle::new	crates/differential/src/oracle.rs:90
  panics	.expect	0.55	decode	crates::differential::oracle::Oracle::drain	crates/differential/src/oracle.rs:255
  ```
- **Code:** `crates/differential/src/oracle.rs`:
  ```rust
  pub fn new(id: NodeId, setup: &Setup, disk: &Disk) -> Oracle {
      let timeout = usize::try_from(setup.timeout_of(id)).expect("a timeout fits");          // :86, 0.35 in-process
      let config = Config {
          election_tick: usize::try_from(setup.election_ticks).expect("a timeout fits"),     // :89, 0.55 decode
          heartbeat_tick: usize::try_from(setup.heartbeat_ticks).expect("an interval fits"), // :90, 0.55 decode
  …
  if let Some(first) = ready.entries().first() {
      let kept = usize::try_from(first.index - 1).expect("an index fits");                   // :255, 0.55 decode
      self.log.truncate(kept);
  ```
- **Why it is wrong:** none of the three converts data from outside the process. `setup.election_ticks` and `setup.heartbeat_ticks` are `u64` fields of a struct the caller built (the same struct whose method call `setup.timeout_of(id)` three lines above is demoted), and `first.index - 1` is the index of a log entry, used on the next line as the length to truncate a `Vec` to. The demotion rule ("the converted value was a length, an index, a bounded value or a local call") sees a local call and misses a plain field read of a parameter and arithmetic on a field named `index`. Expected: a `try_from` between integer types whose operand is a field path of a parameter or local (no call into a decoder, no bytes, no string) is `decode(in-process)`, and so is one whose result is used as a `Vec` length or index.
- **Waived meanwhile:** `// unruster: ok(panics/.expect) 2026-12-07 — a number of ticks the test's own setup holds, on a 64-bit target — unruster FIELD_REPORTS 2026-12-07 #44` above `crates/differential/src/oracle.rs:89` and `:90`, and the same with `the index of an entry the oracle just handed over` above `:255` (fleetpicket). Two more sites of the same kind since (unruster 0.1.105, step 1.7 of fleetpicket), waived the same way: `usize::try_from(self.storage.base().0 - before).expect("a count fits")` in `Oracle::snapshot` (`crates/differential/src/oracle.rs`, a difference of two indexes of the store) and `usize::try_from(index - self.base.0 - 1).expect("an index fits")` in `Held::place` (`crates/differential/src/store.rs`, an index minus a field of `self`)
- **Resolution (0.1.106):** a `usize::try_from` whose operand is a field of a place the program holds (a parameter, a local, `self`, a plain-valued local method of one), arithmetic over such fields, or a local bound to one, is `decode(in-process)`. A conversion to a narrower type is still asked about. Test: `panics::tests::a_field_the_program_holds_fits_a_usize`.

### 2026-12-07 #45 — divergence (Message): a `matches!` with a guard that asks one question of one variant is paired with a sibling that sorts several variants — fleetpicket   [fixed in 0.1.106]

- **Version:** unruster 0.1.104
- **Command:** `unruster audit --gating-only`, from the fleetpicket repository root
- **Row:** `divergence	Message	0.50	name+scope	VoteResponse	crates::differential::pair::Pair::deliver_ours	crates/differential/src/pair.rs:436	crates::differential::pair::Pair::send_ours [2/4]	crates/differential/src/pair.rs:425`
- **Code:** `crates/differential/src/pair.rs`:
  ```rust
  fn send_ours(&mut self, from: NodeId, asked_late: Option<NodeId>) {
      …
      let late_rejection = asked_late == Some(to)
          && matches!(message, Message::VoteResponse(VoteResponse { kind: VoteKind::Vote, outcome: VoteOutcome::Rejected, .. }));
      if late_rejection { … }
      else if matches!(message, Message::VoteRequest(_) | Message::VoteResponse(_)) { self.ours_votes.push(…); }
  }

  fn deliver_ours(&mut self, from: NodeId, to: NodeId, message: Message) {
      let asked_late = matches!(
          &message,
          Message::VoteRequest(request) if request.kind == VoteKind::Vote && request.term < node.term()
      );
      node.receive(from, message);
      self.send_ours(to, asked_late.then_some(from));
  }
  ```
- **Why it is wrong:** `deliver_ours` does not dispatch on `Message`: it asks one yes-or-no question, "is this a request for a vote of a term that is over", and hands every message to `node.receive` whatever the answer. A `VoteResponse` cannot be such a request, so there is no arm for it to be missing from. The sibling sorts what a node *sent* into "vote traffic" and the rest, which is another question. Expected: a `matches!` (or `if let`) on a single variant **with a guard**, whose result is a `bool` and whose non-matching case falls through to the same code, is a predicate and not one of a family of dispatches; it should not be compared with a sibling's variant set, or at most as advisory.
- **Waived meanwhile:** `// unruster: ok(divergence/Message::VoteResponse) 2026-12-07 — it asks only whether a message is a request for a vote of a term that is over, and delivers every message — unruster FIELD_REPORTS 2026-12-07 #45`, above `crates/differential/src/pair.rs:436` (fleetpicket)
- **Resolution (0.1.106):** a `matches!` on one variant with an `if` guard is a predicate: `divergence` does not pair it with a sibling's variant set. Test: `a_guarded_one_variant_matches_is_a_predicate_not_a_dispatch`.

### 2026-12-07 #46 — error-swallows (.unwrap_or_default): an `Option` from a local closure named `get` is classified `io` — typescripter   [fixed in 0.1.106]

- **Version:** unruster 0.1.104
- **Command:** `unruster audit --gating-only`, from the typescripter repository root
- **Row:** `error-swallows	.unwrap_or_default	0.60	io	remote::html_loads	src/remote.rs:334`
- **Code:** `src/remote.rs:334` (typescripter). Reproduced in a fresh crate:
  ```rust
  struct Attr { name: String, value: String }
  fn rels(attrs: &[Attr]) -> Vec<String> {
      let get = |n: &str| attrs.iter().find(|a| a.name == n);
      get("rel")
          .map(|r| r.value.split_ascii_whitespace().map(str::to_string).collect())
          .unwrap_or_default() // error-swallows .unwrap_or_default 0.60 io
  }
  ```
  Renaming the closure `get` → `found` makes the row go away, so the class comes from the name alone.
- **Why it is wrong:** `get` is a local closure whose body is `Iterator::find`: it returns an `Option`, and `None` (the tag has no `rel` attribute) is an ordinary answer, not a swallowed error, let alone I/O. Expected: a callee that resolves to a local closure (or whose body is visible) is classified by that body, not by its name; `.unwrap_or_default()` on an `Option` from `find` is not an error swallow. Kin of #40 (a `HashMap::get` making a call `io`).
- **Waived meanwhile:** `// unruster: ok(error-swallows/.unwrap_or_default) 2026-12-07 — an absent rel attribute is no rel, not an error: get is a local find over the tag's attributes — unruster FIELD_REPORTS 2026-12-07 #46`, above `src/remote.rs:334` (typescripter)
- **Resolution (0.1.106):** a call of a local closure is read by the closure's body when deciding whether the value is an `Option`, so `get("rel").map(…).unwrap_or_default()` over a `find` is a benign Option default (0.25, hidden in audit). Test: the swallows fixture's `rels`.

### 2026-12-07 #47 — concepts (signature): `strip` as the only shared word clusters four unrelated `(&str) -> String` functions across three modules — typescripter   [fixed in 0.1.106]

- **Version:** unruster 0.1.104
- **Command:** `unruster audit --gating-only`, from the typescripter repository root
- **Row:** `concepts	signature	0.73	4	strip	(&str) -> String	src/findings.rs:135	findings::strip_digits	duplicate	remote::strip_css_comments src/remote.rs:184  tsconfig::strip_jsonc src/tsconfig.rs:65  tsconfig::strip_trailing_commas src/tsconfig.rs:125`
- **Code:** `findings::strip_digits` (drops digits from a message for a line-free fingerprint), `tsconfig::strip_jsonc` (blanks `//` and `/* */` comments and trailing commas of JSONC, `"` strings only), `tsconfig::strip_trailing_commas` (its helper), `remote::strip_css_comments` (blanks CSS `/* */` comments; `'` and `"` strings end at a newline; `//` is not a comment in CSS, `url(//cdn…)` is a URL). The row appeared when the fourth was added; with three it was below the gating tier.
- **Why it is wrong:** the only shared word is the verb `strip`, which is Rust API vocabulary (`str::strip_prefix`, `strip_suffix`), the same way `as_str`/`run`/`build` are, and the explain text says such clusters are not reported. The functions are three different jobs over three grammars in three modules; the JSONC and CSS comment blankers cannot share one implementation (`//` is a comment in one and a URL in the other). Expected: `strip` (like `trim`, `split`) is API vocabulary for `signature` clusters, or a cluster whose members span modules and share only a verb is demoted.
- **Waived meanwhile:** the line `--suggest-waivers` prints, reason naming this report, above `src/findings.rs:135` (typescripter)
- **Resolution (0.1.106):** `strip`, `trim` and `split` are API vocabulary for the `signature` view. Test: `concept_families_never_gate_and_strip_is_api_vocabulary`.

### 2026-12-07 #48 — near-clones: two one-line lookups whose one differing leaf is the field they search — Merquette   [fixed in 0.1.106]

- **Version:** unruster 0.1.105
- **Command:** `unruster audit --gating-only`, from `~/projects/Merquette` (the gate's step)
- **Row:** `near-clones	asks/contrasts	0.75	1	2	29	uses→contrasts	Server/Etabli/mq-estimate/src/bills.rs:446	Server::Etabli::mq-estimate::bills::asks	Server/Etabli/mq-estimate/src/bills.rs:451	Server::Etabli::mq-estimate::bills::contrasts	free`
- **Code:**
  ```rust
  /// Whether `key` is a question a tool raises.
  pub fn asks(key: &str) -> bool {
      TOOLS.iter().any(|t| t.uses.iter().any(|u| u.key == key))
  }

  /// Whether `key` is a contrast a tool draws.
  pub fn contrasts(key: &str) -> bool {
      TOOLS.iter().any(|t| t.contrasts.iter().any(|c| c.key == key))
  }
  ```
- **Why it is wrong:** each is a one-expression predicate over a different field of the same table (`uses`, `contrasts`, two distinct key sets the server validates apart). The delta is the whole meaning of each body, not drift between copies, and the body is one line: extracting it (a function taking a field accessor, `fn(&Tool) -> impl Iterator<Item = &str>`) is longer and less readable than the two lines. Same family as #37 (a type-name-only delta) and #25's `is_member/is_admin`: a one-statement body whose only difference is the field or callee it names should not gate, or at least not at 0.75.
- **Waived meanwhile:** the line `--suggest-waivers` prints, above `Server/Etabli/mq-estimate/src/bills.rs:446` (Merquette), its reason naming this report.
- **Resolution (0.1.106):** same rule as #37: `asks`/`contrasts` lists at 0.55, not gated. Test: `a_per_rpc_wrapper_pair_ranks_below_the_gate_and_drift_still_gates`.

### 2026-12-07 #49 — doc-drift (panics-doc-unbacked): a `# Panics` section over a body that is one call of a sibling whose body makes the assertion — fleetpicket   [fixed in 0.1.106]

- **Version:** unruster 0.1.105
- **Command:** `unruster audit --gating-only`, from the fleetpicket repository root
- **Row:** `doc-drift	panics-doc-unbacked	0.80	crates/raft/src/node.rs:417	crates::raft::node::Node::new	documents a `# Panics` section over a body with no panic, index, or assertion site`
- **Code:** `crates/raft/src/node.rs`:
  ```rust
  impl Node {
      /// A node as it starts …
      ///
      /// # Panics
      ///
      /// When the log holds an entry of a term after the stored one. …
      pub fn new(config: Config, durable: HardState, log: Log, now: Monotonic, draw: u64) -> Result<Node, ConfigError> {
          Node::with_snapshot(config, durable, log, None, now, draw)
      }

      /// A node as it starts, with the snapshot its disk holds …
      ///
      /// # Panics
      ///
      /// When the log holds an entry of a term after the stored one, …
      pub fn with_snapshot(config: Config, durable: HardState, log: Log, snapshot: Option<Snapshot>, now: Monotonic, draw: u64) -> Result<Node, ConfigError> {
          …
          assert!(log.last().term <= durable.term, "…");
          …
      }
  }
  ```
  The row appeared when step 1.7 moved the body of `new` into `with_snapshot` and left `new` as the call with no snapshot.
- **Why it is wrong:** `Node::new` panics exactly as its section says: its whole body is a call of `Node::with_snapshot`, in the same `impl`, whose body holds the `assert!` and which documents the same panic. The doc has not drifted; removing the section from `new` would make the documentation wrong for the constructor most callers use. Expected: a `# Panics` section is backed when the body calls a function of the same crate that has a panic site (or its own backed `# Panics` section), at least for a direct call that the body returns.
- **Waived meanwhile:** `// unruster: ok(doc-drift/Panics) 2026-12-07 — the body is one call of Node::with_snapshot, which makes the assertion this section names — unruster FIELD_REPORTS 2026-12-07 #49`, above `crates/raft/src/node.rs:417` (fleetpicket)
- **Resolution (0.1.106):** a `# Panics` section is backed when the body calls a crate fn every declaration of whose name has a panic site or a `# Panics` section. Test: `doc_drift::tests::a_panics_section_over_a_call_of_a_panicking_sibling_is_backed`.

### 2026-12-07 #50 — scope (production): a workspace crate that another crate names under `[dev-dependencies]`, and every crate reached only through it, is left out of the production scope — fleetpicket   [fixed in 0.1.106]

- **Version:** unruster 0.1.105
- **Command:** `unruster audit --gating-only`, `unruster inventory`, `unruster outline crates/store/src/start.rs`, from the fleetpicket repository root
- **Row:** no row, which is the defect. `unruster inventory` lists no item of `crates/core`, `crates/store`, `crates/wire` or `crates/sim` (0 of 185, 182, 259 and 361 items that `--scope all` lists), `unruster metrics` names no function of them, and the gate's audit says `clean` without having looked at them. `outline` on one of their files says:
  ```
  note: `crates/store/src/start.rs` exists but was not scanned (it is out of --scope, excluded, or gitignored) — try --scope all
  (this run exits 2 because the target did not resolve — the scan itself succeeded. The lines above are the answer.)
  ```
- **Code:** a workspace of four library crates, each `pub fn <name>_fn() -> u32 { 1 }`:
  ```toml
  # crates/inner/Cargo.toml   — no dependencies
  # crates/helper/Cargo.toml
  [dependencies]
  inner = { path = "../inner" }
  # crates/user/Cargo.toml
  [dev-dependencies]
  helper = { path = "../helper" }
  # crates/other/Cargo.toml   — no dependencies
  ```
  `unruster inventory` prints `other_fn` and `user_fn` only; `--scope all` prints all four. In fleetpicket: `fleetpicket-differential` has `fleetpicket-sim` under `[dev-dependencies]`; `sim` depends on `core`, `store` and `wire`, which nothing else depends on yet (the binary crate gains them in stage 2).
- **Why it is wrong:** `core`, `store` and `wire` are production crates: the member, what is on disk and the messages as bytes, the riskiest code of the repository. That a simulation crate uses them, and a test crate uses the simulation, does not make them test code. The gate step has passed without auditing them, and nothing in its output says that three crates were classed as tests: the summary line counts findings, not what was scanned. Expected: a crate is test support only when it is itself only ever a dev-dependency *and* says so (or is named so in a configuration); a crate's own `[dependencies]` are not pulled out of production with it. At the least the audit's summary should name the crates it left out of the scope, so that a clean gate cannot be read as a clean tree. `--scope all` is no substitute in the gate: it adds every test function's rows (99 gating rows here, most of them `.expect` in tests).
- **Waived meanwhile:** nothing, and nothing changed in the repository: the gate step stays as it is and the three crates wait for the fix.
- **Resolution (0.1.106):** a crate production does not reach is test support only when a `[dev-dependencies]` edge names it or a word of its name is `test`, `tests`, `testing`, `testkit`, `testutil(s)` or `mock(s)`; the crates it reaches through normal edges stay production. Audit's digest ends `not scanned, as test-support crate(s): … (`--scope all` scans them)` when the graph left any crate's files out. Tests: `what_a_dev_dependency_depends_on_stays_in_the_production_scope`, `workspace::tests::what_a_dev_dependency_depends_on_stays_production`.

### 2026-12-07 #51 — error-swallows (let-else-ok): a let-else over a callee whose every `Err` was built by a function that records the error, in an `extern "C"` fn whose else returns its failure sentinel — Fabbaro   [fixed in 0.1.106]

- **Version:** unruster 0.1.105
- **Command:** `unruster audit --gating-only`, from the Fabbaro repository root
- **Row:** `error-swallows	let-else-ok	0.55	io	crates::fab-ffi::fab_session_open	crates/fab-ffi/src/lib.rs:201`
- **Code:**
  ```rust
  fn fail(status: FabStatus, message: impl Into<String>) -> FabStatus {
      set_last_error(message); // thread-local last-error slot
      status
  }
  unsafe fn read_str<'a>(text: *const c_char, what: &str) -> Result<&'a str, FabStatus> {
      if text.is_null() {
          return Err(fail(FAB_ERR_NULL_ARGUMENT, format!("{what} is null")));
      }
      unsafe { CStr::from_ptr(text) }.to_str().map_err(|_| fail(FAB_ERR_INVALID_UTF8, format!("{what} is not valid UTF-8")))
  }
  /// Open a project. Returns null on failure; call `fab_last_error` for why.
  pub unsafe extern "C" fn fab_session_open(path: *const c_char) -> *mut FabSession {
      let Ok(path) = (unsafe { read_str(path, "project path") }) else {
          return std::ptr::null_mut(); // flagged
      };
      …
  }
  ```
- **Why it is wrong:** nothing is dropped. Every `Err` that `read_str` returns was made by `fail()`, which has already written the message to the crate's last-error slot; the `Err` only carries the status code. A constructor that returns a pointer can only signal failure by returning null, which is the FFI's documented convention ("Returns null on failure; call fab_last_error for why"). Rewriting it as `match … { Err(_) => return null }` would dodge the row without changing anything. Expected: a let-else is reported when every `Err` path of the callee goes through a function that records the error (writes a thread-local/global slot or logs, and returns its status argument); at the least, a let-else whose else returns `std::ptr::null_mut()` (or a status constant) inside an `extern "C"` fn should rank below the gating threshold.
- **Waived meanwhile:** the line `--suggest-waivers` prints, reason naming this report, above `crates/fab-ffi/src/lib.rs:201` (Fabbaro)
- **Resolution (0.1.106):** a let-else inside an `extern "…"` fn whose else is a bare `return` of a null pointer, a literal or a constant is benign (`returns-sentinel`): the failure is passed on through the only channel the ABI has. Outside an extern fn the same shape still gates. Test: the swallows fixture's `session_open`, `session_check`, `session_open_rust`.

### 2026-12-07 #52 — concepts (doc): a cluster the tool itself calls `taxonomy` still gates, and a per-module record struct of one name and one doc sentence is a `duplicate` at five members — fleetpicket   [fixed in 0.1.106]

- **Version:** unruster 0.1.105
- **Command:** `unruster audit --gating-only`, from the fleetpicket repository root
- **Row:** two rows, both gating:
  `concepts	doc	0.70	11	rules	"the rules each of which a test can take out"	crates/model/src/election.rs:48	crates::model::election::ElectionRules	taxonomy	crates::model::failsafe::FailsafeRules … crates::model::views::ViewsRules crates/model/src/views.rs:93`
  `concepts	doc	0.95	5	seen	"what happened that the properties are stated ove"	crates/model/src/handover.rs:144	crates::model::handover::Seen	duplicate	crates::model::role::Seen crates/model/src/role.rs:92  crates::model::syncset::Seen crates/model/src/syncset.rs:182  crates::model::takeover::Seen crates/model/src/takeover.rs:69  crates::model::views::Seen crates/model/src/views.rs:161`
- **Code:** `crates/model/src/*.rs`: one module per model of the exhaustive checker, each with its own switches and its own record of what a step did:
  ```rust
  // election.rs
  /// The rules, each of which a test can take out.
  pub struct ElectionRules { pub restart_keeps_vote: bool, pub restart_keeps_term: bool, /* … */ }
  // handover.rs
  /// The rules, each of which a test can take out.
  pub struct HandoverRules { pub release_after_stop: bool, pub order_of_giving_up: bool, /* … */ }
  /// What happened that the properties are stated over.
  pub struct Seen { pub out_of_order: bool, pub released_running: bool, /* … */ }
  // role.rs
  /// What happened that the properties are stated over.
  pub struct Seen { pub promoted_without_lease: bool, pub promoted_twice: bool, /* … */ }
  ```
  Eleven `…Rules` structs and five `Seen` structs; no two share a field.
- **Why it is wrong:** (1) The `rules` cluster has eleven members and the row says `via taxonomy`. `unruster explain concepts` says such a cluster is "*demoted* rather than reported … so you do not have to waive what the tool already accepted", yet at 0.70 it still holds the exit code open, and the only way past it is the waiver the text says is not needed. Expected: a `taxonomy` cluster does not gate (or the explanation says that it can). (2) The `seen` cluster is the same family one size smaller: a struct of flags per model, one per module, the same name by design, and not one field in common, so there is no canonical declaration to convert the others to. Five members is under the threshold of six and it is called `duplicate` at 0.95. Expected: for the `doc` view, same-named structs in sibling modules whose field sets are disjoint count as a family as `taxonomy` does, or rank under the gate; the doc sentence alone says less than the fields do.
- **Waived meanwhile:** `// unruster: ok(concepts/doc:the_rules_each_of_which_a_test_can_take_out) 2026-12-07 — one struct of switches per model, with no field in common — unruster FIELD_REPORTS 2026-12-07 #52` above `crates/model/src/election.rs:48`, and `// unruster: ok(concepts/doc:what_happened_that_the_properties_are_stated_ove) 2026-12-07 — one record of flags per model, with no field in common — unruster FIELD_REPORTS 2026-12-07 #52` above `crates/model/src/handover.rs:144` (fleetpicket)
- **Resolution (0.1.106):** a cluster the tool calls a family (`taxonomy`, `shape`, `family`, `roles`) scores 0.65 at most and never gates; a `doc` cluster of same-named structs, one per module, no two sharing a field, is a family `via roles`. Two same-named structs sharing their fields stay a duplicate. Test: `concept_families_never_gate_and_strip_is_api_vocabulary`.

### 2026-12-07 #53 — divergence (Node): a one-variant `matches!` without a guard, the whole body of an `is_<variant>` predicate, is paired with a sibling that maps several variants — pg_vitess   [fixed in 0.1.107]

- **Version:** unruster 0.1.106
- **Command:** `unruster audit --gating-only`, from the pg_vitess repository root
- **Row:** `divergence	Node	0.50	name+scope	A_Star	crates::sql::gram::is_string	crates/sql/src/gram.rs:127	crates::sql::gram::name_list_to_string [2/223]	crates/sql/src/gram.rs:961`
- **Code:** `crates/sql/src/gram.rs`:
  ```rust
  /// `IsA(n, String)`.
  pub fn is_string(node: &Option<Node>) -> bool {
      matches!(node, Some(Node::String(_)))
  }

  fn name_list_to_string(names: &List) -> String {
      names.iter().map(|n| match n {
          Some(Node::String(s)) => s.clone(),
          Some(Node::A_Star(_)) => "*".into(),
          _ => String::new(),
      }).collect::<Vec<_>>().join(".")
  }
  ```
- **Why it is wrong:** `is_string` is a predicate named after the one variant it tests; an `A_Star` is not a `String`, so there is no arm for it to be missing from. #45 made a one-variant `matches!` *with an `if` guard* a predicate; the same holds without a guard when the `matches!` is the whole body of a `-> bool` function (here one of a family `is_list`, `is_string`, `is_integer`, … each testing its own variant). Expected: a one-variant `matches!` that is a function's whole `bool` result is a predicate and is not compared with a sibling's variant set.
- **Waived meanwhile:** `// unruster: ok(divergence/Node::A_Star) 2026-12-07 — the predicate IsA(n, String), which asks about one variant only — unruster FIELD_REPORTS 2026-12-07 #53`, above `crates/sql/src/gram.rs:127` (pg_vitess)
- **Resolution (0.1.107):** a one-variant `matches!` that is the whole body of a `-> bool` fn named `is_<variant>` (case and underscores aside) is a predicate. The name is the signal: without it the rule also silenced `handle_anchor_delete_anim`, the whole-body one-variant `matches!` that forgot its twin's variant and is the case `divergence` was built for. Test: `a_whole_body_one_variant_matches_is_a_predicate`. The pg_vitess waiver was removed with `waivers --orphaned --remove`.

### 2026-12-07 #54 — divergence (Ty, Stmt): matches in one `impl` that ask different questions of a type enum, each ending in an arm that fails with the variant's name, are paired as one dispatch — pg_vitess   [fixed in 0.1.107]

- **Version:** unruster 0.1.106
- **Command:** `unruster audit --gating-only`, from the pg_vitess repository root
- **Rows:**
  ```
  divergence	Ty	0.80	name+scope	Embedded	crates::sql-gen::actions::Ctx::type_call	crates/sql-gen/src/actions.rs:1041	crates::sql-gen::actions::Ctx::call [5/16]	crates/sql-gen/src/actions.rs:1114
  divergence	Ty	0.48	scope	Str	crates::sql-gen::actions::Ctx::type_call	crates/sql-gen/src/actions.rs:1041	crates::sql-gen::actions::Ctx::cond [5/16]	crates/sql-gen/src/actions.rs:872
  divergence	Ty	0.48	scope	Str	crates::sql-gen::actions::Ctx::call	crates/sql-gen/src/actions.rs:1109	crates::sql-gen::actions::Ctx::cond [5/16]	crates/sql-gen/src/actions.rs:872
  divergence	Ty	0.48	scope	Str	crates::sql-gen::actions::Ctx::call	crates/sql-gen/src/actions.rs:1114	crates::sql-gen::actions::Ctx::cond [5/16]	crates/sql-gen/src/actions.rs:872
  divergence	Ty	0.45	scope	List	crates::sql-gen::actions::Ctx::place	crates/sql-gen/src/actions.rs:627	crates::sql-gen::actions::Ctx::type_call [4/16] (+1 more sibling(s))	crates/sql-gen/src/actions.rs:1041
  divergence	Stmt	0.48	scope	Expr	crates::sql-gen::actions::defer_stores	crates/sql-gen/src/actions.rs:1767	crates::sql-gen::actions::assigns_result [5/9]	crates/sql-gen/src/actions.rs:1588
  ```
  (line numbers before the waivers were added)
- **Code:** `crates/sql-gen/src/actions.rs`, a C-to-Rust translator whose `Ty` enum is the type of a translated expression. Each match asks something else of it:
  ```rust
  // cond: how a comparison with NULL is written
  let test = match ty {
      Ty::List => format!("{code}.is_empty()"),
      Ty::Node | Ty::Str | Ty::Ptr(_) | Ty::Cell => format!("{code}.is_none()"),
      t => return Err(format!("{} compared with NULL", t.rust())),
  };
  // type_call, IsA: what IsA can test
  let code = match ty {
      Ty::Node | Ty::Cell => code,
      Ty::Ptr(s) if s == name => return Ok((format!("{code}.is_some()"), Ty::Bool)),
      Ty::List => format!("Some(Node::List({code}.clone()))"),
      t => return Err(format!("IsA of {}", t.rust())),
  };
  // call: whether a returned value can hold a node
  let stores = matches!(proto.ret, Ty::Node | Ty::Cell | Ty::List | Ty::Ptr(_));
  // call: how an argument the callee changes is passed
  let code = match (p, &ty) {
      (Ty::Ptr(s), Ty::Ptr(t)) if s == t => format!("gram::deref(&mut {code})"),
      (Ty::Ptr(s), Ty::Embedded(t)) if s == t => format!("&mut {code}"),
      (Ty::Node, Ty::Node | Ty::Cell) | (Ty::List, Ty::List) => format!("&mut {code}"),
      _ => return Err(format!("{name}: changed argument of type {}", ty.rust())),
  };
  ```
  and `defer_stores`, whose `match s { Stmt::Block(b) => …, Stmt::If(..) => …, Stmt::Foreach(..) => …, Stmt::Switch(..) => …, _ => {} }` only recurses into the statements a statement holds, against `assigns_result`, which asks whether a statement assigns `$$`.
- **Why it is wrong:** a `Str` can be compared with NULL but is not a node, so `IsA` of it, a changed argument of it and "a returned string stores a node" are all rightly absent; an `Embedded` struct is not a node either; a `List` is no node to cast to a struct. In every `Ty` case the omitted variant falls into a last arm that **fails with an error naming the variant** (`t => return Err(format!("IsA of {}", t.rust()))`): that is handling, deliberately, not an omission. And the 0.80 row pairs `IsA`'s match with the changed-argument match because both mention `Embedded`, though one takes a single `Ty` and the other a `(Ty, Ty)` pair. `Stmt::Expr` holds no statements, so the recursion has nothing to do with it. Expected: (1) a catch-all arm that returns an `Err` (or panics) built from the scrutinee counts as handling every variant it catches, so the match is not a candidate; (2) a match on a tuple is not paired with a match on one of its elements; (3) optionally, a match whose arms only recurse into the variant's own children is a traversal, not a dispatch, and variants without children are not missing from it.
- **Waived meanwhile:** at `crates/sql-gen/src/actions.rs` (pg_vitess), each with reason `— unruster FIELD_REPORTS 2026-12-07 #54`: `ok(divergence/Ty::List)` above the cast match in `Ctx::place`; `ok(divergence/Ty::Embedded)` and `ok(divergence/Ty::Str)` above the `IsA` match in `Ctx::type_call`; `ok(divergence/Ty::Str)` above `let stores` and above the changed-argument match in `Ctx::call`; `ok(divergence/Stmt::Expr)` above the recursion in `defer_stores`.
- **Resolution (0.1.107):** (1) a match whose catch-all arm (unguarded) fails — `Err(…)`, possibly returned and inside a one-statement block, or `panic!`/`unreachable!`/`unimplemented!` — with an error naming the arm's binding or an identifier of the scrutinee (`self` aside) is `rejecting`, and a rejecting site is never the lean side of a pair. An error naming nothing it caught (`_ => Err("unsupported")`) stays an omission. This retires the `place`, `IsA` and changed-argument rows. (2) Not done: with (1) the 0.80 row's lean side already rejects, and splitting a tuple scrutinee's variants by element is a larger change than any row here needs. (3) Not done, and the two remaining rows are not defects of the check: `let stores = matches!(…)` is a classification and `defer_stores` a traversal whose catch-all is `{}`, both shaped exactly like a handler that forgot a variant; their waivers stay in pg_vitess as judgments, without this report's name. Test: `a_catch_all_that_fails_naming_the_value_is_not_the_lean_side`.

### 2026-12-07 #55 — near-clones, clones (and dead-code): a file that starts `// @generated` is analysed as hand-written, and no waiver can reach it — pg_vitess   [fixed in 0.1.107]

- **Version:** unruster 0.1.106
- **Command:** `unruster audit --gating-only`, from the pg_vitess repository root
- **Row:** `exit 1: clones ×2 (crates/sql/src/generated/nodes.rs:12681), near-clones ×377 (crates/sql/src/generated/nodes.rs:12769)`; for example
  ```
  near-clones	r938/r946	0.80	1	3	152	1→2	crates/sql/src/generated/actions.rs:984	crates::sql::generated::actions::r938	crates/sql/src/generated/actions.rs:996	crates::sql::generated::actions::r946	free
  near-clones	clear_locations	0.95	1	8	42	result→format	crates/sql/src/generated/nodes.rs:12769	crates::sql::generated::nodes::CaseWhen::clear_locations	crates/sql/src/generated/nodes.rs:12962	crates::sql::generated::nodes::JsonIsPredicate::clear_locations	free
  clones	clear_locations	0.80	5	25	crates/sql/src/generated/nodes.rs:12681	crates::sql::generated::nodes::FuncExpr::clear_locations	…
  ```
  and, before the generator was changed to emit only the conversions it uses, `dead-code	impl-fn	priv	crates::sql::generated::actions::Yv::into_aind	crates/sql/src/generated/actions.rs:273`.
- **Code:** `crates/sql/src/generated/nodes.rs` (223 node structs with a `write` and a `clear_locations` each) and `crates/sql/src/generated/actions.rs` (2,312 functions, one per action of PostgreSQL's `gram.y`), both written by the repository's own generator `pgv-sql-gen` and checked by a test to equal its output. Each begins:
  ```rust
  // @generated by pgv-sql-gen from vendor/postgresql-19.0/src/backend/parser/gram.y.
  // Do not edit: run `cargo run -p pgv-sql-gen` to write it again.
  ```
  They are included as `#[rustfmt::skip] #[path = "generated/actions.rs"] mod actions;` from `crates/sql/src/lib.rs`, with `#![allow(dead_code, clippy::all, …)]` inside.
- **Why it is wrong:** the near-clones are real (gram.y's actions for `MODE_PLPGSQL_ASSIGN1/2/3` differ by one constant, and `clear_locations` of two structs with the same field kinds differs by the field names), but there is no edit to make: the file is never edited, the generator writes one body per item by design, and gram.y is vendored. The gate stays red with no way out: a waiver above `mod actions;` / `pub mod nodes;` in `lib.rs` does not reach the `#[path]` file (tried: 386 → 386 rows), and the generator cannot write waivers keyed by pairs it does not know (`ok(near-clones/r938/r946)`); writing an unkeyed one above each of 2,535 items would leave thousands of orphaned waivers. Expected: a file whose first comment line contains `@generated` (the convention rustfmt, GitHub linguist, Phabricator and the Go toolchain's `// Code generated … DO NOT EDIT.` use) is left out of the replication checks (`clones`, `near-clones`, `conversion-pairs`, `pass-through`) and of `dead-code` for private items, or at most reported as advisory; and a waiver above a `mod` declaration covers a `#[path]`/out-of-line module's items, as it does an inline one's.
- **Waived meanwhile:** nothing (no waiver can be placed); pg_vitess's gate fails on these 379 rows until this is fixed.
- **Resolution (0.1.107):** a file whose comment block before the first line of code contains `@generated`, or `Code generated` with `DO NOT EDIT`, is generated (`parse::is_generated_source`, kept on the parsed file). `clones` drops a group whose every copy is in generated files; `near-clones` drops an edge whose two bodies are, before families are built, so a generated pair can neither be a row nor chain a family. A hand-written copy of a generated body is still reported. Not done: `dead-code` still reports items in generated files (the dead `Yv::into_aind` was a real defect of the generator, fixed there), and a waiver above a `mod` declaration still does not reach a `#[path]` file. Test: `bodies_alike_only_inside_generated_files_are_not_replication`. pg_vitess's audit: 379 gating rows to 0.

### 2026-12-07 #56 — dead-code: the functions prost-build writes for every enum are gated in a generated file — fleetpicket   [fixed in 0.1.109]

- **Version:** unruster 0.1.106
- **Command:** `unruster audit --gating-only`, from the fleetpicket repository root
- **Row:** eight rows, two for each enum of the `.proto` files, for example
  ```
  dead-code	impl-fn	pub	crates::wire::generated::fleetpicket_v1::Level::as_str_name	crates/wire/src/generated/fleetpicket_v1.rs:256
  dead-code	impl-fn	pub	crates::wire::generated::fleetpicket_v1::Level::from_str_name	crates/wire/src/generated/fleetpicket_v1.rs:265
  ```
  They appeared with 0.1.106: the fix of #50 put `crates/wire` into the production scope, where it belongs.
- **Code:** `crates/wire/src/generated/fleetpicket_v1.rs`, written by the repository's generator `fleetpicket-wire-gen`, which runs `prost-build` and adds a header. The gate checks that the committed file equals the generator's output. `prost-build` writes for every enum:
  ```rust
  impl Level {
      pub fn as_str_name(&self) -> &'static str { match self { Self::Unspecified => "LEVEL_UNSPECIFIED", … } }
      pub fn from_str_name(value: &str) -> ::core::option::Option<Self> { match value { … } }
  }
  ```
- **Why it is wrong:** the same defect as #55, seen from a second repository and a third-party generator: the functions are dead, and there is no edit to make. The file is never edited, `prost-build` has no switch that leaves them out, and nothing in fleetpicket spells a value's name. Expected: a file that says it is generated (`// @generated`, which the header now begins with) is not held to `dead-code`, or is reported once as "generated, not analysed" in the advisory part.
- **Waived meanwhile:** unlike in #55 a waiver can be placed here, because the generator is the repository's own: `fleetpicket-wire-gen` writes `// unruster: ok(dead-code/as_str_name) 2026-12-07 — prost-build writes it for every enum, and no code of fleetpicket spells a value's name — unruster FIELD_REPORTS 2026-12-07 #56` (and the same for `from_str_name`) above each of the eight functions (`waived` in `crates/wire-gen/src/main.rs`). When this is fixed, `unruster waivers --orphaned` lists them and that function goes.
- **Resolution (0.1.109):** dead-code leaves out items in files whose leading comments say `@generated` and counts them in its summary ("N in generated file(s) not listed"). Test: `dead_fns_in_a_generated_file_are_counted_not_listed`.

### 2026-12-07 #57 — concepts (newtype): four numbers of unrelated things over `u64` gate at 0.98, as #33's resolution foresaw — fleetpicket   [fixed in 0.1.109]

- **Version:** unruster 0.1.106
- **Command:** `unruster audit --gating-only`, from the fleetpicket repository root
- **Row:** `concepts	newtype	0.98	4	id	(u64)	crates/core/src/world.rs:24	crates::core::world::RequestId	duplicate	crates::core::world::ProposalId crates/core/src/world.rs:29  crates::raft::node::WriteId crates/raft/src/node.rs:135  crates::raft::types::NodeId crates/raft/src/types.rs:10`
- **Code:**
  ```rust
  // crates/core/src/world.rs
  /// The name a process gives one of its disk requests, to recognise the answer by.
  pub struct RequestId(pub u64);
  /// The name the one who proposes gives a proposal, to recognise the answer by.
  pub struct ProposalId(pub u64);
  // crates/raft/src/node.rs
  /// The name of one write, of the term and vote or of the log, to report it done by.
  pub struct WriteId(u64);
  // crates/raft/src/types.rs
  pub struct NodeId(u64);
  ```
- **Why it is wrong:** #33's resolution says of this cluster "if those three are unrelated too, the generic-word rule needs to go further". They are, and with `ProposalId` (which 0.1.106 sees since #50 put `crates/core` into the production scope) there are four: a request a process makes of its disk or host, a proposal somebody puts to a member, a write of the Raft node, a member of the group. None is converted into another, no function takes two of them in one role, `WriteId` is numbered by the node in order and private while the others are chosen by their owner, and the reason each is a type is that a request's number must not be passed for a proposal's. The only shared word is `Id`. More members of a generic-word cluster are not more evidence: a code base that names its counters carefully has many. Expected: a cluster whose only shared word is a generic identifier word gates on evidence that members stand for one thing (a conversion between two of them, a function generic over them, the same doc sentence), not on its size.
- **The waiver's key** is still `concepts/newtype:id:u64` (#33's second point): it hides a fifth `SomethingId(u64)` that really would duplicate one of these.
- **Waived meanwhile:** `// unruster: ok(concepts/newtype:id:u64) 2026-12-07 — four numbers of unrelated things (a request of a process, a proposal, a write, a member), each a type of its own so that none is passed for another — unruster FIELD_REPORTS 2026-12-07 #57`, above `crates/core/src/world.rs:24`.
- **Resolution (0.1.109):** a newtype cluster whose only shared word is a generic identifier word (`id`, `key`, `index`, `no`, `num`) is capped below the gate, whatever its size or module count, when every member has a name of its own and no two share a doc sentence. It shows as `via generic`. A repeated name or a shared sentence keeps it gating. Tests: `differently_named_ids_need_evidence_to_gate`, plus the updated `three_id_newtypes_over_one_primitive_cluster`.

### 2026-12-07 #58 — doc-drift (errors-doc-unbacked): a function that returns the crate's own alias of `Result` is said to return no `Result` — pg_vitess   [fixed in 0.1.109]

- **Version:** `unruster 0.1.107`
- **Command:** `unruster audit --gating-only`, from the repository root
- **Row:** `doc-drift	errors-doc-unbacked	0.85	crates/sql/src/printer/quote.rs:21	crates::sql::printer::quote::name	documents an `# Errors` section, but returns Res<String>` (six rows, one per public function of the file)
- **Code:** a crate of one file reproduces it:

  ```rust
  pub struct Refused;

  /// What this crate's functions return.
  pub type Res<T = ()> = Result<T, Refused>;

  /// A name in double quotes.
  ///
  /// # Errors
  ///
  /// When the name is empty.
  pub fn name(name: &str) -> Res<String> {
      if name.is_empty() {
          return Err(Refused);
      }
      Ok(format!("\"{name}\""))
  }
  ```

- **Why it is wrong:** `Res<T>` is a type alias of `Result<T, Refused>` declared in the same crate (in pg_vitess: `pub(crate) type Res<T = ()> = Result<T, Unprintable>` in `crates/sql/src/printer.rs`), so the function does return a `Result` and its `# Errors` section is backed. The check reads the return type by its last path segment and does not look the alias up, though the alias is an item of the tree it parsed. An alias whose name ends in `Result` (`io::Result`) presumably passes by its name alone; one with another name does not.
- **Waived meanwhile:** nothing. The six functions are the public ones of `pgv_sql::printer::quote`; their signatures now spell `Result<_, Unprintable>` out, as `printer::print` already did, because the alias is private to the crate and rustdoc would show a name the reader cannot follow. Crate-private functions that return `Res` carry no `# Errors` section, so no row is left.
- **Resolution (0.1.109):** errors-doc-unbacked resolves the tree's type aliases of `Result`/`Option` (`type Res<T = ()> = Result<T, Refused>`), aliases of aliases included. Test: `an_errors_section_over_an_alias_of_result_is_backed`.

### 2026-12-08 #59 — divergence (Node): in a printer over an AST enum of 223 variants, a match that rejects through a helper and matches that share one common word of their functions' names are paired as twins — pg_vitess   [fixed in 0.1.109]

- **Version:** unruster 0.1.107
- **Command:** `unruster audit --gating-only`, from the pg_vitess repository root
- **Rows:**
  ```
  divergence	Node	0.67	name+scope	String	crates::sql::printer::session::Writer::copy_option_in_words	crates/sql/src/printer/session.rs:900	crates::sql::printer::session::Writer::copy_options [3/223]	crates/sql/src/printer/session.rs:949
  divergence	Node	0.50	name+scope	ReturnStmt	crates::sql::printer::functions::Writer::create_event_trigger	crates/sql/src/printer/functions.rs:361	crates::sql::printer::functions::Writer::create_function [2/223]	crates/sql/src/printer/functions.rs:164
  divergence	Node	0.50	name+scope	TypeName	crates::sql::printer::objects::Writer::alter_object_depends	crates/sql/src/printer/objects.rs:582	crates::sql::printer::objects::Writer::object [2/223] (+1 more sibling(s))	crates/sql/src/printer/objects.rs:262
  divergence	Node	0.50	name+scope	TypeName	crates::sql::printer::objects::Writer::alter_object_depends	crates/sql/src/printer/objects.rs:599	crates::sql::printer::objects::Writer::object [2/223] (+1 more sibling(s))	crates/sql/src/printer/objects.rs:262
  ```
  (line numbers before the waivers were added)
- **Code:** `crates/sql/src/printer/`, where `impl Writer` (one type, spread over 18 files) holds one function per statement of PostgreSQL's grammar, and `Node` is the raw parse tree's enum of 223 variants. Two shapes:

  (a) A catch-all arm that rejects through a helper, with the arm's binding:
  ```rust
  pub(crate) fn unsupported<T>(node: &Node, place: &'static str) -> Result<T, Unprintable> {
      Err(Unprintable::Unsupported { node: node.name(), place })
  }

  // copy_option_in_words: the columns of FORCE QUOTE, in COPY's older syntax
  match columns {
      Node::A_Star(_) => self.word("*"),
      Node::List(columns) if !columns.is_empty() => self.name_list(columns, "column")?,
      other => return unsupported(other, "columns of a COPY option"),
  }
  // copy_options: the value of any option, in the syntax with parentheses
  match &option.arg {
      None => Ok(()),
      Some(Node::String(text)) => w.string(text),
      Some(Node::A_Star(_)) => { w.word("*"); Ok(()) }
      Some(Node::List(items)) => { … }
      …
  }
  ```

  (b) Matches that ask unrelated questions, in functions whose names share a word every other function of the `impl` has too:
  ```rust
  // create_event_trigger: the values of one filter, WHEN tag IN ('a', 'b')
  match &filter.arg {
      Some(Node::List(values)) if !values.is_empty() => { … }
      _ => return invalid("a filter of an event trigger without values"),
  }
  // create_function: the body of a function in SQL
  match sql_body {
      None => Ok(()),
      Some(Node::ReturnStmt(returns)) => self.return_stmt(returns),
      Some(Node::List(body)) => …,
      …
  }
  // alter_object_depends: the extension's name
  match extname {
      Some(Node::String(extension)) => self.name(extension),
      _ => invalid("an extension without a name"),
  }
  // object: how each kind of object is named (a type by a TypeName, a function by an
  // ObjectWithArgs, an operator class by a List, …)
  match (kind, object) {
      (OBJECT_TYPE | OBJECT_DOMAIN, Node::TypeName(name)) => self.type_name(name),
      …
  }
  ```
- **Why it is wrong:** (a) #54's resolution made a match whose catch-all fails "with an error naming the arm's binding" a rejecting site, never the lean side. `other => return unsupported(other, …)` is that: the helper's whole body is `Err(…)` built from the node it is given, and its return type is the crate's `Result`. Only the literal `Err(…)` is recognised; a function of the tree whose body is one `Err(…)` (or `-> Result` and called with the binding as the last expression of the arm) is not looked up. Besides, the columns of `FORCE QUOTE` are a list of names or `*` in the grammar; a string is no column list. (b) The filter values of an event trigger and the body of a function have nothing in common but `create_`, which 40 functions of this `impl` start with; an extension's name and the way an object of each kind is named share `object`. The rich sides name 2 of 223 variants: on an enum this wide every match names a handful, each place of the grammar its own, so "the sibling names one more variant" is what any two sites look like and not the "forgot one" shape. Expected: (1) a catch-all arm that returns a call passing its binding to a function whose body is a single `Err(…)` is rejecting; (2) a pairing whose only kin is a word shared by most functions of the scope (`create`, `alter`, `object` here) is no `name+scope` pairing, or the score accounts for how few of the enum's variants either side names (2 and 1 of 223).
- **Not reported here:** two more rows of the same run pair `copy_options` with `copy_option_in_words` on `Node::Boolean`. Those two functions are real siblings (the two syntaxes of `COPY`'s options) and the difference is meant (the lean sites read the items of an option's list, which are strings; a truth value is never an item), so they carry plain waivers.
- **Waived meanwhile:** in pg_vitess, each with reason `— unruster FIELD_REPORTS 2026-12-08 #59`: `ok(divergence/Node::String)` above the columns match in `copy_option_in_words` (`crates/sql/src/printer/session.rs`); `ok(divergence/Node::ReturnStmt)` above the filter match in `create_event_trigger` (`crates/sql/src/printer/functions.rs`); `ok(divergence/Node::TypeName)` above both matches in `alter_object_depends` (`crates/sql/src/printer/objects.rs`).
- **Resolution (0.1.109):** (1) a catch-all arm that calls a fn of the tree whose whole body is one `Err(…)`, passing its own binding, is rejecting, as #54's `Err(…)` naming the value is. (2) A name word carried by at least five fns, and at least a tenth, of one scope (`create_` in a printer) no longer counts toward name kinship between two of them. Test: `a_rejecting_helper_and_a_scope_wide_word_are_no_divergence`.

### 2026-12-08 #60 — error-swallows (effect): a trait method named `read` on an in-memory cursor is ranked an `io` effect, so `.ok()` on a decode of bytes in hand gates at 0.55 — pg_vitess   [fixed in 0.1.109]

- **Version:** `unruster 0.1.107`
- **Command:** `unruster audit --gating-only`, from the root of pg_vitess
- **Row:** `error-swallows	.ok	0.55	io	crates::wire::seq::Iter::next	crates/wire/src/seq.rs:168`
- **Code:** `crates/wire/src/seq.rs:168`, reduced:
  ```rust
  pub struct Cursor<'a> { rest: &'a [u8], message: &'static str }   // a slice, no I/O
  pub trait Item<'a>: Copy {
      fn read(c: &mut Cursor<'a>) -> Result<Self, ProtocolError>;   // parses bytes in hand
  }
  impl<'a, T: Item<'a>> Iterator for Iter<'a, T> {
      type Item = T;
      fn next(&mut self) -> Option<T> {
          // … the bytes were read once already, with every error propagated, when the
          // message was decoded; this second pass over them cannot fail
          T::read(c).ok()
      }
  }
  ```
- **Why it is wrong:** the callee is a trait method whose receiver is a `&mut Cursor<'a>` over a `&[u8]` and whose error type is a decoding error; nothing in it reaches a file, socket or process. The `io` effect seems to come from the name `read` alone. By the check's own scale this is `decode` ("a parse or convert of data already in hand"), which does not gate. Expected: the effect of a call follows the callee's signature (receiver and argument types that are in-memory slices or cursors, an error type that is not `std::io::Error` or a known I/O error), and a method named `read` that is resolved to a trait of the workspace is not taken for `std::io::Read::read`.
- **Waived meanwhile:** in pg_vitess, `ok(error-swallows/.ok)` above `crates/wire/src/seq.rs:168`, reason `— unruster FIELD_REPORTS 2026-12-08 #60`.
- **Resolution (0.1.109):** a trait method with no default body is pure when every workspace impl of it is: impls are also declared under the trait's name. A call through a type parameter (`T::read(c)`) resolves to the workspace's trait methods of that name and nothing else, so the `.ok()` is `decode` at 0.25. Tests: `a_trait_method_is_as_pure_as_its_impls`, `a_trait_read_a_workspace_expect_and_a_panicking_err_arm`.

### 2026-12-08 #61 — error-swallows (advisory): a workspace method named `expect` is taken for `Option::expect`, and `Err(_) => unreachable!()` is counted as a swallowed error — pg_vitess   [fixed in 0.1.109]

- **Version:** `unruster 0.1.107`
- **Command:** `unruster audit --changed-since HEAD`, from the root of pg_vitess
- **Rows:**
  ```text
  	.expect	0.35	unknown	crates::auth::client::ClientLogin::prove	crates/auth/src/client.rs:190
  	.expect	0.35	unknown	crates::auth::server::ServerLogin::last	crates/auth/src/server.rs:166
  	match-err-wild	0.50	unknown	crates::auth::scram::hmac	crates/auth/src/scram.rs:57
  ```
- **Code:**
  ```rust
  pub struct Attrs<'a> { rest: &'a [u8] }
  impl<'a> Attrs<'a> {
      /// The next attribute, which must be `attr`.
      pub fn expect(&mut self, attr: u8) -> Result<&'a [u8], Malformed> { … }
  }
  let nonce = attrs.expect(b'r').map_err(|_| malformed())?;   // client.rs:190

  let mut mac = match <Hmac<Sha256> as KeyInit>::new_from_slice(key) {
      Ok(mac) => mac,
      Err(_) => unreachable!("HMAC takes a key of any length"),   // scram.rs:57
  };
  ```
- **Why it is wrong:** (a) `attrs.expect(b'r')` resolves to `Attrs::expect`, a method of the workspace that returns a `Result` and cannot panic; the `.expect` rows treat it as `Option::expect`/`Result::expect` by name, the same name-only classification as #60. The `.map_err(|_|)` rows on the same lines are right. (b) An `Err(_)` arm whose body diverges with `unreachable!`/`panic!` drops no failure: it turns it into a panic, which `panics-undocumented` already reports (rightly, until a `# Panics` section was added). `match-err-wild` should not score such an arm as a swallow.
- **Waived meanwhile:** nothing; the rows are advisory.
- **Resolution (0.1.109):** (a) panics reports `.expect(arg)` only when `arg` can be the `&str` message: a non-string literal (`b'r'`) never is, and when the tree declares its own `expect` method only a string, macro or name is. (b) error-swallows does not record an `Err(_)` arm whose body is `panic!`/`unreachable!`/`unimplemented!`/`todo!`; panics reports it. Test: `a_trait_read_a_workspace_expect_and_a_panicking_err_arm`.

### 2026-12-08 #62 — error-swallows: `.unwrap_or_else(|_| Err(…))` that turns a timeout's `Elapsed` into an `io::Error` which is then logged gates at 0.65 as a swallowed error — pg_vitess   [fixed in 0.1.108]

- **Version:** `unruster 0.1.107`
- **Command:** `unruster audit --gating-only`, from `~/projects/pg_vitess`
- **Row:** `error-swallows	.unwrap_or_else	0.65	unknown	crates::pg_vitess::router::cancel	crates/pg_vitess/src/router.rs:436`
- **Code:**
  ```rust
  if let Err(e) = tokio::time::timeout(CANCEL_LIMIT, send)
      .await
      .unwrap_or_else(|_| Err(io::Error::from(ErrorKind::TimedOut)))
  {
      log::warning(&format!("a cancel request did not reach {server}: {e}"));
  }
  ```
- **Why it is wrong:** the closure ignores the `Elapsed` value but not the error: it maps
  the outer `Result<io::Result<T>, Elapsed>` to an `io::Result<T>` whose `Err` is the
  timeout, and that error is logged on the next line. A closure whose body is `Err(…)`
  (or `Some(Err(…))`) converts the error, it does not swallow it; the check could treat
  `unwrap_or_else(|_| Err(..))` as a conversion, as it treats `map_err`.
- **Waived meanwhile:** none: the code became a `match` that names the time limit in its
  message, which reads better on its own merits; this entry stands for the pattern.
- **Resolution (0.1.108):** a `.unwrap_or_else` whose closure's value is `Err(…)` or `Some(Err(…))` hands the failure on in the value, as `map_err` does: it is benign (`converts-to-err`, hidden in audit, listed with `--include-logged`) and never counts as a substitution. Test: the swallows fixture's `cancel` and `next_reply`.

### 2026-12-08 #63 — divergence (Node): two readers of different kinds of constant are paired as twins because one reads the kind the other leaves to its catch-all — pg_vitess   [fixed in 0.1.110]

- **Version:** unruster 0.1.109
- **Command:** `unruster audit --gating-only`, from the root of pg_vitess
- **Row:**
  ```
  divergence	Node	0.50	name+scope	Boolean	crates::serve::effect::constant_string	crates/serve/src/effect.rs:484	crates::serve::effect::constant_bool [2/223]	crates/serve/src/effect.rs:496
  ```
- **Code:** `crates/serve/src/effect.rs` (pg_vitess):
  ```rust
  /// A constant written as a string …
  fn constant_string(node: Option<&Node>) -> Option<String> {
      match node? {
          Node::A_Const(c) => match &c.val {
              Some(Node::String(s)) => Some(s.clone()),
              _ => None,
          },
          Node::TypeCast(cast) => constant_string(cast.arg.as_ref()),
          _ => None,
      }
  }

  /// A constant `true` or `false` …
  fn constant_bool(node: Option<&Node>) -> Option<bool> {
      match node? {
          Node::A_Const(c) => match &c.val {
              Some(Node::Boolean(b)) => Some(*b),
              Some(Node::String(s)) => /* "true", "on", … */,
              _ => None,
          },
          Node::TypeCast(cast) => constant_bool(cast.arg.as_ref()),
          _ => None,
      }
  }
  ```
- **Why it is wrong:** the two functions read different things and return different
  types (`Option<String>`, `Option<bool>`). A boolean is not a string, so
  `constant_string` leaving `Node::Boolean` to its `_ => None` is its specification,
  not a forgotten arm. The pairing rests on the shared word `constant_` and the same
  scope; the return types differ, which could tell readers of different kinds apart.
- **Waived meanwhile:** `// unruster: ok(divergence/Node::Boolean) 2026-12-08 — …
  unruster FIELD_REPORTS 2026-12-08 #63` above the `A_Const` match in `constant_string`
  (`crates/serve/src/effect.rs`).
- **Resolution (0.1.110):** divergence skips a pair of readers named for their own kinds. The rich side's name has a word of its own (`bool`) naming a variant only it reads (`Boolean`), and the lean side's a word of its own (`string`) naming a variant it reads (`String`). Test: `readers_named_for_their_own_kinds_are_no_twins`.

### 2026-12-08 #64 — dead-code: an unused public method is kept alive by calls to another type's method of the same name, on a receiver whose type its constructor names — pg_vitess   [fixed in 0.1.110]

- **Version:** `unruster 0.1.109`
- **Command:** `unruster audit --gating-only` and `unruster dead-code`, from the repository root
- **Row:** none: `crates::serve::pooled::Pooled::wants_client_input` and
  `Pooled::wants_server_input` (`crates/serve/src/pooled.rs`) have no caller and are
  not reported. `unruster callers wants_client_input` lists six call sites, every one a
  `heuristic` match on a `Session`:
  `crates::pg_vitess::router::session	.wants_client_input	heuristic	crates/pg_vitess/src/router.rs:322`
- **Code:** two types with a method of one name, one of them called:
  ```rust
  pub struct Session; pub struct Pooled;
  impl Session { pub fn wants_client_input(&self) -> bool { true } }
  impl Pooled  { pub fn wants_client_input(&self) -> bool { true } } // no caller
  fn run() {
      let s = Session::new();          // the receiver's type is named here
      if s.wants_client_input() {}     // credited to Session's and to Pooled's
  }
  ```
- **Why it is wrong:** the receiver `s` is bound by `let mut s = Session::new(…)`
  (`crates/pg_vitess/src/router.rs:250`), so its type is known from the constructor's
  path, and the call can only be `Session::wants_client_input`. Crediting every method
  of that name hides an unused one whenever a sibling type shares the name, which is
  the usual case for two machines driven the same way (here the stage-1 session and
  the pooled one). Where the receiver's type cannot be told, crediting all is right;
  where a `let` names it with `Type::new(…)`, `Type { … }` or `: Type`, the call
  resolves to that type.
- **Waived meanwhile:** nothing (a miss). The two methods are kept: the binary calls
  them in the next part of the work.
- **Resolution (0.1.110):** dead-code types a method call's receiver when it is a local or parameter bound once in its fn with a certain type of the tree: `let s = Type::new(…)` where `new` returns `Self`/`Type`, `Type::open(…)?` returning a `Result`/`Option` of it, `Type { … }`, `let s: Type`, or `s: &Type`. When the type declares the method inherently, the call keeps only that type's method alive. Any other receiver still keeps every method of the name alive. Test: `a_call_on_a_local_of_known_type_keeps_only_that_types_method`.

### 2026-12-08 #65 — error-swallows (effect): a failed `read_dir` inside a glob walk gates at 0.55, though "cannot read the directory" is the defined answer "no matches" (glibc `glob` without `GLOB_ERR`) — rdnf5   [fixed in 0.1.110]

- **Version:** `unruster 0.1.109`
- **Command:** `unruster audit --gating-only`, from `~/projects/rdnf5`
- **Row:** `error-swallows	let-else-ok	0.55	io	crates::rdnf-conf::option::glob_nosort	crates/rdnf-conf/src/option.rs:316`
- **Code:**

  ```rust
  /// glibc's `glob(pattern, GLOB_NOSORT)`, component by component.
  fn glob_nosort(pattern: &str) -> Vec<PathBuf> {
      // …
      for dir in &paths {
          let Ok(entries) = std::fs::read_dir(dir) else {
              continue; // an unreadable directory matches nothing, as in glibc
          };
          for entry in entries.flatten() { /* fnmatch the name */ }
      }
      // …
  }
  ```

- **Why it is wrong:** the function translates libdnf's `addFromFiles`, which calls
  `glob(…, GLOB_MARK | GLOB_NOSORT, NULL, …)`: no `GLOB_ERR`, no error callback, so glibc skips a
  directory it cannot open and the pattern simply matches fewer paths. The `Err` is not "the only
  report of whether an external effect worked": no effect happened (a directory listing is a pure
  read), and the empty result *is* the specified outcome, exactly like a parse cascade's fallback.
  Every rewrite that keeps the behaviour (`match … Err(_) => {}`, `.into_iter().flatten()`) only
  hides the same thing from the check. A read whose failure is a defined "nothing found" (listing
  a directory for matches, `read_dir` in a search path) could rank below the gate, or the check
  could recognise a `continue`/empty fallback inside a loop that collects matches.
- **Waived meanwhile:** `// unruster: ok(error-swallows/let-else-ok) 2026-12-08 — glibc glob without GLOB_ERR skips unreadable directories — unruster FIELD_REPORTS 2026-12-08 #65`, above `crates/rdnf-conf/src/option.rs:316` in rdnf5.
- **Resolution (0.1.110):** `let Ok(x) = read_dir(…)` (or `metadata`/`symlink_metadata`, as a fn or a method) whose `else` is a bare `continue` is benign `unlisted-skip`: a search skipping what it cannot list. It is hidden in `audit` and listed with `--include-logged`. Test: the swallows fixture's `glob_nosort`.

### 2026-12-08 #66 — concepts (signature): command-string builders named `*_cmd` are clustered per signature, so four unrelated ones gate at 0.84 while the same family at 45 and 18 members is demoted as a taxonomy — FleetCptn (vpsmanager)   [fixed in 0.1.112]

- **Version:** `unruster 0.1.110`
- **Command:** `unruster audit --gating-only`, from `~/projects/FleetCptn/vpsmanager`
- **Row:** `concepts	signature	0.84	4	cmd	(&str, &[String]) -> String	src/apply.rs:1096	apply::standalone_issue_cmd	duplicate	apply::set_mirrors_cmd src/apply.rs:1525  collect::remove_cmd src/collect.rs:173  tool::check_cmd src/tool.rs:134`
- **Code:** vpsmanager names every function that builds a shell command for a host `<what>_cmd`
  (CLAUDE.md, "Hosts are only ever touched through `Host`": a fixed command shape built by a named
  function, so `FakeHost` can answer it). `unruster concepts --kind signature` lists the family:
  `(&str) -> String` ×45 and `(&str, &str) -> String` ×18, both `taxonomy` at 0.65, `(&[&str]) ->
String` ×11, `(u32) -> String` ×7. The gating cluster is the same family at `(&str, &[String]) ->
String`: a certbot command for a lineage and its domains, a dnf `baseurl` list for a repository, an
  `rm` of collected files under a root, and (new in this change) a `sha256sum -c` plus `readlink`
  check of a fleet tool's commands. It held three members and did not gate; the fourth made it gate.
- **Why it is wrong:** the four share a name word and a signature and nothing else: no two build the
  same command, take the same kind of thing, or could share a body. They are members of one
  project-wide family of about a hundred `*_cmd` builders, which the check already accepts where a
  signature happens to have six or more members (`via taxonomy`). Splitting the family by
  signature makes its small signatures look like duplicates: a cluster of 2 to 5 gates, the same
  functions at 6 would not. The size that decides `taxonomy` could be the name word's family across
  signatures (here `cmd` ×100), or a word that names a module-crossing family of that size could
  demote every cluster under it. A waiver for another signature of the same family has been in
  `src/probe.rs` since 2026-10-19.
- **Waived meanwhile:** `// unruster: ok(concepts/signature:cmd) 2026-12-08 — four unrelated command builders of the *_cmd family; nothing to share — unruster FIELD_REPORTS 2026-12-08 #66`, above `src/apply.rs:1096` (`apply::standalone_issue_cmd`).
- **Resolution (0.1.112):** a `signature` cluster formed on a name word that at least 24 fns of the tree carry in the same place, whatever their signature (`WORD_FAMILY`, twice `SHAPE_FAMILY`), is a family: `via taxonomy`, capped under the gate, and counted in the summary as "of a name word 24+ fn(s) carry across signatures". vpsmanager's four `(&str, &[String]) -> String` builders of the ~100-strong `*_cmd` family drop from 0.84 to 0.59. Test: `a_small_signature_of_a_large_name_word_family_does_not_gate`.

### 2026-12-08 #67 — error-swallows (effect): removing a temporary file on a function's error path, after the real error was built, gates at 0.90 as a swallowed mutation — rdnf5   [fixed in 0.1.112]

- **Version:** `unruster 0.1.110`
- **Command:** `unruster audit --gating-only`, from `~/projects/rdnf5`
- **Row:** `error-swallows	let-_	0.90	mutation	crates::rdnf-solv::sack::unlink	crates/rdnf-solv/src/sack.rs:207`
- **Code:**

  ```rust
  /// `unlink(path)` after a failed cache write: libdnf ignores its result, the write's error being
  /// the one reported.
  fn unlink(path: &str) {
      let _ = std::fs::remove_file(path);
  }

  // every caller is on an error path that returns the write's own error:
  if rc != 0 {
      let msg = format!("While writing primary cache {tmp} repowriter write failed: {rc}");
      unlink(&tmp);
      return Err(msg);
  }
  ```

- **Why it is wrong:** this translates libdnf's `write_main`/`write_ext` (`dnf-sack.cpp`), whose
  `done:` label calls `unlink(tmp_fn_templ)` and ignores the result: the cache write already failed
  and its error is what goes to the caller; the temporary file is best-effort cleanup (the next run
  makes a new `mkstemp` name, and dnf's `clean` removes leftovers). Reporting the unlink's failure
  instead would replace the real cause; reporting both would change libdnf's message, which rdnf5
  must keep. The discard is not "the only report of whether an effect worked": the function's
  result already says the effect (the cache write) failed. A `let _ =` of a removal (`remove_file`,
  `remove_dir_all`) reached only from `Err`-returning branches, or in a helper whose every caller
  is such a branch, is cleanup, like a drop guard, and could rank below the gate.
- **Waived meanwhile:** `// unruster: ok(error-swallows/let-_) 2026-12-08 — cleanup after a failed cache write, as libdnf ignores unlink — unruster FIELD_REPORTS 2026-12-08 #67`, above `crates/rdnf-solv/src/sack.rs:207` in rdnf5.
- **Resolution (0.1.112):** a `let _ =` of a removal (`remove_file`, `remove_dir`, `remove_dir_all`) is benign `error-path-cleanup` in either of two places. First, in a block that returns `Err` (`return Err(…)`, an `Err` tail, `bail!`). Second, in a fn called only as a statement of such blocks, or of an error handler that passes its own error on (`|e, …| { unlink(&tmp); e }`). It is hidden in `audit`. rdnf5's `sack::unlink` drops from 0.90 to 0.30. Test: the swallows fixture's `unlink`/`write_cache`, with `forget` as the control that still gates.

### 2026-12-08 #68 — error-swallows (effect): a failed `fopen` of a cache file whose `else` returns the function's defined "not cached" answer gates at 0.55 — rdnf5   [fixed in 0.1.112]

- **Version:** `unruster 0.1.110`
- **Command:** `unruster audit --gating-only`, from `~/projects/rdnf5`
- **Row:** `error-swallows	let-else-ok	0.55	io	crates::rdnf-solv::sack::try_to_use_cached_solvfile	crates/rdnf-solv/src/sack.rs:240`
- **Code:**

  ```rust
  /// `try_to_use_cached_solvfile`: `Ok(false)` when the cache is missing or not for this
  /// `repomd.xml`; an error only when libsolv cannot read a cache whose header matched.
  fn try_to_use_cached_solvfile(path: &str, /* … */) -> Result<bool, String> {
      let Ok(fp) = CFile::open(path, "r") else {
          return Ok(false);
      };
      // read the header; a mismatch is also Ok(false); a matching cache libsolv
      // cannot load is Err
  }
  ```

- **Why it is wrong:** libdnf's function opens `<cachedir>/<repo>.solv` with `fopen` and returns
  `FALSE` when it cannot: a cache that is not there (or not readable) means "load from the
  metadata instead", which every caller then does. It is the same kind of defined answer as #65's
  unreadable directory, but through a file open whose `else` returns a value of the function's own
  result type (`Ok(false)`, documented as "not used") rather than a `continue` in a search. No
  effect happened (an open for reading), and the caller acts on the answer. A `let Ok(f) =
  open(…)` / `File::open` / a wrapper named `open` whose `else` returns `Ok(<literal>)` or `None`
  from a function whose doc or name says "try"/"cached"/"if present" could rank as a benign
  cache miss, below the gate.
- **Waived meanwhile:** `// unruster: ok(error-swallows/let-else-ok) 2026-12-08 — a cache that cannot be opened is not used, as libdnf's fopen check — unruster FIELD_REPORTS 2026-12-08 #68`, above `crates/rdnf-solv/src/sack.rs:240` in rdnf5.
- **Resolution (0.1.112):** `let Ok(f) = …open(…) else { return Ok(false) }` is benign `cache-miss`. The `else` must return `Ok(<bool or int literal>)`, `Ok(None)`, `None` or a literal, and the enclosing fn's name must say the read may find nothing (`try`, `cached`/`cache`, `maybe`, `optional`, `…if_present`, `…if_exists`). It is hidden in `audit`. Test: the swallows fixture's `try_to_use_cached_solvfile`, with `load_settings` as the control.

### 2026-12-08 #69 — gate --hook: "repeat the write and it will go through" does not hold once an unrelated edit shifts the line of any listed declaration — UnRuster   [fixed in 0.1.112]

- **Version:** `unruster 0.1.110` (the release binary the repository's `PreToolUse` hook runs)
- **Command:** the `Write|Edit` hook `"$CLAUDE_PROJECT_DIR/target/release/unruster gate --hook"`, writing a new `src/cascade.rs` (a check module: `pub struct Opts`, `pub fn run`, private helpers)
- **Row:** `unruster gate: 127 existing declaration(s) may already be what you are about to write in …/src/cascade.rs: … struct Opts [shape] NearClonesArgs — has the same 3 field types (src/main.rs:939) … (… If this really is a new concept, repeat the write and it will go through.)`, then, for the identical content after an edit to `src/main.rs` in between, the same 127 rows with `(src/main.rs:947)`, blocked again
- **Code:** `seen_before` (`src/hook.rs:217`) keys the acknowledgment on the finding *text*, and the text carries `file:line` of every existing declaration it lists. Any edit anywhere that moves one of them (here: adding a `mod` line and a flag to `main.rs`) gives the same proposal a new key, so the retry the message promises is refused. With 127 rows the chance that some listed line moves between two writes is high.
- **Why it is wrong:** the message says the retry is the acknowledgment; the key should be the proposal (its declarations, their kinds and the matched existing items by qualified path), not the line numbers of the matches, which the findings elsewhere in this tool already leave out of their fingerprints. Secondary, and the reason the list was long enough for this to bite: 120 of the 127 rows were `run` and `Opts` matching the same name in every other check module, the per-module convention the tree is built on; a name declared in more than N sibling modules could fold into one `convention` row.
- **Waived meanwhile:** nothing; the third, unchanged retry went through.
- **Resolution (0.1.112):** `gate --hook`'s warn-once store keys a proposal with the line of every `file.rs:N` (and `:N-M`) left out, so an unrelated edit that moves a listed declaration no longer turns the same proposal into a new one. The secondary suggestion, folding a name declared in many sibling modules into one `convention` row, is not done. Test: `hook::tests::line_numbers_do_not_make_a_proposal_new`.

### 2026-12-09 #70 — error-swallows (effect): listing a directory whose absence or unreadability is the defined answer "no entries" (C's `if ((dir = opendir(p)))`) gates at 0.55–0.60 when the fallback is not a bare `continue` — rdnf5   [fixed in 0.1.113]

- **Version:** `unruster 0.1.111`
- **Command:** `unruster audit --gating-only`, from `~/projects/rdnf5`
- **Rows:**
  - `error-swallows	if-let-ok	0.55	io	crates::rdnf-module::container::Container::new	crates/rdnf-module/src/container.rs:91`
  - `error-swallows	let-else-ok	0.55	io	crates::rdnf-module::container::Container::add_defaults_from_disk	crates/rdnf-module/src/container.rs:368`
  - `error-swallows	.unwrap_or_default	0.60	io	crates::rdnf-module::container::yaml_filenames	crates/rdnf-module/src/container.rs:532`
- **Code:**

  ```rust
  // libdnf ModulePackageContainer's constructor: `std::unique_ptr<DIR> dir(opendir(path)); if (dir) { … }`
  if let Ok(dir) = std::fs::read_dir(&path) {
      for ent in dir.flatten() { /* insert each *.module */ }
  }

  // libdnf addDefaultsFromDisk over getDirContent, which returns {} when opendir fails
  pub fn add_defaults_from_disk(&mut self) -> Result<(), String> {
      let Ok(entries) = std::fs::read_dir(&dir) else {
          return Ok(());
      };
      for ent in entries.flatten() { /* add each file */ }
      Ok(())
  }

  // libdnf getYamlFilenames: an empty vector when opendir fails
  fn yaml_filenames(dir: &Path) -> Vec<String> {
      let mut names: Vec<String> = std::fs::read_dir(dir)
          .map(|d| d.flatten().map(/* name */).filter(/* *.yaml */).collect())
          .unwrap_or_default();
      names.sort();
      names
  }
  ```

- **Why it is wrong:** the same family as #65, in the three other shapes a translation of
  `opendir` takes. Each translates C code that checks `opendir`'s result and treats a missing or
  unreadable directory as having no entries: `/etc/dnf/modules.d`, `/etc/dnf/modules.defaults.d`
  and `/var/lib/dnf/modulefailsafe` are optional, and most hosts have no defaults directory at
  all. A listing is a pure read, so no effect's only report is lost, and the empty result is the
  specified one. #65's fix recognises `let Ok(x) = read_dir(…) else { continue }` only. The
  shapes here are an `if let Ok(dir) = read_dir(…)` with no `else`, a `let … else` returning the
  function's empty success (`Ok(())`), and `read_dir(…).map(collect).unwrap_or_default()`. A
  `read_dir` (or `opendir`-like listing) whose `Err` arm yields the empty value of the function's
  result could be benign `unlisted-skip` in all of them.
- **Waived meanwhile:** the three `--suggest-waivers` lines with the reason `a missing or
  unreadable directory has no entries, as libdnf's opendir check — unruster FIELD_REPORTS
  2026-12-09 #70`, above `crates/rdnf-module/src/container.rs:91`, `:368` and `:532` in rdnf5.
- **Resolution (0.1.113):** `unlisted-skip` now covers three more shapes. (1) `if let Ok(d) = read_dir(…) { … }` with no `else`. (2) `let Ok(d) = read_dir(…) else { return … }` returning an empty answer: `return;`, `Ok(())`, or (an `Ok` of) `Vec::new()`, `vec![]`, `String::new()`, `Default::default()`. (3) `read_dir(…)` under `.map(…)` calls only, ending in `.unwrap_or_default()`. All three are hidden in `audit`. rdnf5's three `container.rs` rows drop from 0.55/0.55/0.60 to 0.20/0.20/0.25. Test: the swallows fixture's `modules_in`, `add_defaults_from_disk` and `yaml_filenames`.

### 2026-12-09 #71 — enum-coverage: a `match` on a crate's own imported `Value` is measured against another crate's enum of the same name, and gates at 0.50 — rdnf5   [fixed in 0.1.114]

- **Version:** `unruster 0.1.113`
- **Command:** `unruster audit --gating-only`, from `~/projects/rdnf5`
- **Row:** `enum-coverage	Value	0.50	1/2	Int	Text	crates/rdnf-conf/src/main_conf.rs:446	crates::rdnf-conf::main_conf::MainConfig::int` (and the same at `crates/rdnf-conf/src/repo_conf.rs:240`, `RepoConfig::int`)
- **Code:** `crates/rdnf-conf/src/main_conf.rs` has `use crate::option::{…, Value, …};` and
  ```rust
  match self.opt(key).value() {
      Some(Value::Int(i)) => *i,
      _ => 0,
  }
  ```
  over `crates::rdnf-conf::option::Value { Bool, Int, Float, Str, List }`. The new crate `rdnf-swdb` declares its own, unrelated `crates::rdnf-swdb::sqlite::Value { Text, Int }` (a value to bind to an SQLite statement). Neither crate depends on the other's `Value`.
- **Why it is wrong:** the match is on rdnf-conf's five-variant `Value`, imported by name in that file; the row measures it against rdnf-swdb's two variants (`1/2`, missing `Text`), which is what lifts it to the gate. Before rdnf-swdb existed the same two arms did not gate. `unruster show Value` lists both enums, so the information to tell them apart is there. Same root as #3/#4 (a name compared by spelling, not by its crate-qualified path), here in enum-coverage. Expected: resolve the matched enum through the file's `use` lines (and the crate) before counting variants; when the name is ambiguous and cannot be resolved, do not gate.
- **Waived meanwhile:** the `--suggest-waivers` line above `crates/rdnf-conf/src/main_conf.rs:446` and `crates/rdnf-conf/src/repo_conf.rs:240`, reason naming this report.
- **Resolution (0.1.114):** `enum-coverage` (and `divergence`, which shares the rule) now resolves a name two crates define through the site's own file before scoring: a `use crate::…`/`self::`/`super::` of the name, or no `use` at all, picks the definition in the site's crate; `use other_crate::…` picks the crate whose directory is that name (hyphens read as underscores). Only when neither settles it does a definition from another crate stand, and then the largest, so a guess cannot lift a row to the gate. rdnf5's two rows are now `1/5` at 0.20, scored against `rdnf-conf`'s own `Value`. Test: `a_match_is_scored_against_the_enum_its_file_imports`.

### 2026-12-09 #72 — concepts (signature): bindgen's bitfield accessors in an `@generated` file gate as five declarations of one concept — rdnf5   [fixed in 0.1.114]

- **Version:** `unruster 0.1.113`
- **Command:** `unruster audit --gating-only`, from `~/projects/rdnf5`
- **Row:** `concepts	signature	0.76	5	raw	(*const Self) -> ::core::ffi::c_uint	crates/rdnf-dbus-sys/src/bindings.rs:691	crates::rdnf-dbus-sys::bindings::DBusError::dummy1_raw	duplicate	…::dummy2_raw …::dummy3_raw …::dummy4_raw …::dummy5_raw` (and the same for `set_dummy1_raw` … `set_dummy5_raw` at `bindings.rs:705`)
- **Code:** `crates/rdnf-dbus-sys/src/bindings.rs`, whose first lines are `// @generated by tools/el9-bindings from EL9's headers: do not edit.`; bindgen 0.72 writes four accessors per C bitfield (`dummy1`, `set_dummy1`, `dummy1_raw`, `set_dummy1_raw`), and libdbus's `DBusError` has five one-bit fields `dummy1` … `dummy5`.
- **Why it is wrong:** the file is generated, says so in the conventional `@generated` marker (which rustfmt and other tools honour), and is never edited: the repair the row suggests (one declaration instead of five) is not available, and the five accessors are bindgen's mechanical output for five distinct C fields, not one concept declared five times. A waiver written into the file is lost at the next regeneration, so rdnf5's generator now writes these two waivers itself. Expected: skip (or demote below the gate) findings in files whose leading comment carries `@generated`, for every check that would ask for the generated code to be changed; at the least, never cluster bindgen's bitfield accessors (`<field>`, `set_<field>`, `<field>_raw`, `set_<field>_raw` of one struct).
- **Waived meanwhile:** `tools/el9-bindings` writes the two `--suggest-waivers` lines above `DBusError::dummy1_raw` and `set_dummy1_raw` in `crates/rdnf-dbus-sys/src/bindings.rs`, reason naming this report.
- **Resolution (0.1.114):** `concepts` drops a cluster whose every member is in a file whose leading comments say `@generated`, and counts it in the summary ("N cluster(s) wholly in generated file(s) not listed"); a cluster with one hand-written member stays. This is the rule `clones`, `near-clones` and `dead-code` already follow (#55, #56). rdnf5's two `DBusError` rows are gone, so `tools/el9-bindings` no longer needs to write its two waivers. Test: `a_concept_cluster_wholly_in_a_generated_file_is_counted_not_listed`.

### 2026-12-09 #73 — enum-coverage: `use some_crate::Level` is not resolved when the crate's package name differs from its directory (`fleetpicket_state` in `crates/state`), and the fallback to "the largest" enum of the name lifts six correct matches to the gate — fleetpicket   [fixed in 0.1.115]

- **Version:** `unruster 0.1.114`
- **Command:** `unruster audit --gating-only`, from `~/projects/fleetpicket` (in `buildtools/check.sh`)
- **Row:** `enum-coverage	Level	0.75	3/4	Auto,Confirm,Watch	Unspecified	crates/core/src/permit.rs:27	crates::core::permit::permits`, and the same for `Level` at `crates/stream/src/event.rs:404` (`event::level`), `crates/wire/src/command.rs:33` (`command::level_to`), and for `MemberKind` (`4/5`, missing `Unspecified`) at `crates/net/src/founding.rs:54`, `crates/stream/src/event.rs:413`, `crates/wire/src/command.rs:59`.
- **Code:** `crates/core/src/permit.rs` has `use fleetpicket_state::Level;` and
  ```rust
  match (level, act) {
      (Level::Watch, _) => false,
      (Level::Confirm, DriverAct::TakeOverUnasked) => false,
      (Level::Confirm, DriverAct::GiveUp | DriverAct::TakeOverConfirmed) => true,
      (Level::Auto, _) => true,
  }
  ```
  over `fleetpicket_state::Level { Watch, Confirm, Auto }` (`crates/state/src/level.rs:6`; the package `fleetpicket-state` lives in `crates/state`). The other `Level` in the tree is prost's generated `crates/wire/src/generated/fleetpicket_v1.rs:394` `Level { Unspecified, Watch, Confirm, Auto }` (file marked `@generated`), plus two in `crates/model`. Same for `MemberKind` (`crates/state/src/member.rs:5` against the generated one with `Unspecified`).
- **Why it is wrong:** every match is exhaustive over the enum its file imports, as rustc proves. The rows passed under 0.1.113 on the same code: this is #71's resolution regressing here. Its rule "`use other_crate::…` picks the crate whose directory is that name" misses whenever the package name is not the directory's (`fleetpicket_state` → `crates/state`, the usual layout of a workspace with prefixed package names); the fallback "the largest" then picks the generated four-variant enum, which is what lifts the row to the gate — the opposite of "a guess cannot lift a row". Expected: map a `use` path's first segment to its crate by the package names in the workspace's `Cargo.toml`s (underscored), not by directory names; and when the name still cannot be settled, take the *smallest* candidate (or none), so that an unresolved guess can only lower a score, never raise it. A definition in an `@generated` file should not be the one a hand-written import is scored against when a hand-written one of the name exists.
- **Waived meanwhile:** the six `--suggest-waivers` lines above the rows' sites, reason naming this report.
- **Resolution (0.1.115):** the first segment of a `use` path is matched against each definition's package name (the nearest `Cargo.toml`'s `[package] name`, hyphens as underscores), and against its directory only when no manifest names one. Within the resolved crate a hand-written definition outranks an `@generated` one. A site that neither a `use` nor its own crate settles is now read as exhaustive over its own variants and makes no row: neither the smallest (#71) nor the largest (#73) candidate is safe, so an unsettled guess can no longer produce a row at all. fleetpicket's six rows are gone (6 gating → 0 on a copy with the waivers stripped); rdnf5 stays clean. Test: `a_use_resolves_by_package_name_and_an_unsettled_site_makes_no_row`.

### 2026-12-09 #74 — callers / error-swallows (effect): a path-qualified `libc::unlink(…)` in another crate is resolved as a call of the workspace fn `unlink`, which undoes #67's `error-path-cleanup` and lifts it back to 0.90 — rdnf5   [fixed in 0.1.116]

- **Version:** `unruster 0.1.115`
- **Command:** `unruster audit --gating-only`, from `~/projects/rdnf5`; `unruster callers unlink`
- **Row:** `error-swallows	let-_	0.90	mutation	crates::rdnf-solv::sack::unlink	crates/rdnf-solv/src/sack.rs:233`, and in `callers unlink`: `crates::rdnf-repo::remote::imp::tmpfile	libc::unlink	resolved	crates/rdnf-repo/src/remote.rs:229`
- **Code:** `crates/rdnf-solv/src/sack.rs` is unchanged since #67 (whose fix took this row to 0.30); a new file in another crate calls the C function:

  ```rust
  // crates/rdnf-repo/src/remote.rs (crate rdnf-repo, which does not depend on rdnf-solv)
  let fd = unsafe { libc::mkstemp(buf.as_mut_ptr().cast()) };
  // …
  unsafe { libc::unlink(buf.as_ptr().cast()) };

  // crates/rdnf-solv/src/sack.rs
  fn unlink(path: &str) {
      let _ = std::fs::remove_file(path);
  }
  ```

- **Why it is wrong:** `libc::unlink` names the `libc` crate's extern fn; it cannot reach a private fn of `rdnf-solv` (private, and not a dependency of `rdnf-repo`). Counting it as a caller makes `sack::unlink` "called outside an error path", so #67's rule no longer applies and the row gates again. A call whose path's first segment is an external crate (`libc::`, `std::`, a dependency in Cargo.toml) should not resolve to a workspace item, and a private fn cannot be called from another crate at all.
- **Waived meanwhile:** the waiver `--suggest-waivers` prints, reason `cleanup after a failed cache write, as libdnf ignores unlink — unruster FIELD_REPORTS 2026-12-09 #74`, above `crates/rdnf-solv/src/sack.rs:233` in rdnf5.
- **Resolution (0.1.116):** a call path whose first segment is lower-case and names no module, inline `mod` or package of the tree (`libc::`, `std::`) is another crate's item. `callers` shows such a site as `heuristic` (dropped under `--min-confidence resolved`), and `error-swallows`' cleanup-helper count no longer counts it as a call of the tree's own `unlink`, so #67's rule holds again: rdnf5's `sack.rs:233` is back at 0.30. Tests: the swallows fixture's `tmpfile`, `a_call_through_another_crates_path_is_no_resolved_caller`.

### 2026-12-09 #75 — validation-drift: a parser that validates with `cond.then_some(v)` and `.ok()?` is the "unchecked sibling" among parsers that write `if … { return None; }` — rdnf5   [fixed in 0.1.116]

- **Version:** `unruster 0.1.115`
- **Command:** `unruster audit --gating-only`, from `~/projects/rdnf5`
- **Row:** `validation-drift	0.79	crates::rdnf-conf::option::*parse*	crates/rdnf-conf/src/option.rs:127	crates::rdnf-conf::option::parse_stream_int	crates::rdnf-conf::option::parse_stod  crates::rdnf-conf::option::parse_seconds  crates::rdnf-conf::option::parse_stod_integer`
- **Code:** `crates/rdnf-conf/src/option.rs:125-151` (unchanged; this row did not gate under 0.1.114):

  ```rust
  fn parse_stream_int(text: &str, width: Width) -> Option<i64> {
      // …sign and digits…
      let magnitude: u64 = digits[..len].parse().ok()?;          // no digits: None
      match width {
          Width::I32 => {
              let v = if negative { -i64::try_from(magnitude).ok()? } else { i64::try_from(magnitude).ok()? };
              (I32.0..=I32.1).contains(&v).then_some(v)             // out of range: None
          }
          Width::U32 => {
              let m = u32::try_from(magnitude).ok()?;               // too large: None
              Some(i64::from(if negative { m.wrapping_neg() } else { m }))
          }
      }
  }
  // the sibling it is compared with:
  fn parse_stod_integer(text: &str) -> Option<(i64, usize)> {
      // …
      if len == 0 { return None; }
      // …
  }
  ```

- **Why it is wrong:** the function checks more than its siblings (no digits, overflow, the `int32` range), all deciding what it accepts; it spells the range guard as `cond.then_some(v)`, the expression form of `if cond { Some(v) } else { None }`, which the check already counts in its `if … { Err(e) } else { Ok(v) }` form. `bool::then_some`/`then` as a function's tail (and `filter(|v| range.contains(v))`) could count as a guard; with that, this cohort has no unchecked member.
- **Waived meanwhile:** the waiver `--suggest-waivers` prints, reason `range and overflow are checked with then_some and ok()? — unruster FIELD_REPORTS 2026-12-09 #75`, above `crates/rdnf-conf/src/option.rs:127` in rdnf5.
- **Resolution (0.1.116):** a `bool::then_some` / `bool::then` call that is the fn's answer (its tail, through blocks, `if` branches and `match` arms) counts as a `guard-return-none`: it is `if cond { Some(v) } else { None }` as an expression. One inside a closure (`filter_map(|n| c.then_some(n))`) does not. rdnf5's `parse_stream_int` now validates and its cohort has no unchecked member. Test: unit `a_then_some_answer_counts_as_a_return_none_guard`.

### 2026-12-09 #76 — error-swallows (effect): removals that are cleanup — a temporary directory removed in `Drop::drop`, and a target removed before a create or rename that reports the failure itself — gate at 0.90 — rdnf5   [fixed in 0.1.116]

- **Version:** `unruster 0.1.115`
- **Command:** `unruster audit --gating-only`, from `~/projects/rdnf5`
- **Row:** `error-swallows	let-_	0.90	mutation	crates::rdnf-core::repo::TmpDir::drop	crates/rdnf-core/src/repo.rs:579`, and `crates::rdnf-core::repo::remove_any` at `crates/rdnf-core/src/repo.rs:586` and `:588`
- **Code:**

  ```rust
  /// Removes a temporary directory when dropped (libdnf's `Finalizer`).
  struct TmpDir(String);
  impl Drop for TmpDir {
      fn drop(&mut self) {
          let _ = std::fs::remove_dir_all(&self.0);
      }
  }

  /// `dnf_remove_recursive`, `dnf_ensure_file_unlinked`: errors ignored.
  fn remove_any(path: &Path) {
      if path.is_dir() && !path.is_symlink() {
          let _ = std::fs::remove_dir_all(path);
      } else {
          let _ = std::fs::remove_file(path);
      }
  }
  // its callers, translating libdnf's Repo::Impl::fetch:
  remove_any(Path::new(&repodir));
  DirBuilder::new().recursive(true).mode(0o755).create(&repodir)
      .map_err(|e| LoadError::Repo(format!("Cannot create directory \"{repodir}\": …")))?;
  // …
  if target.symlink_metadata().is_ok() { remove_any(&target); }
  std::fs::rename(&temp, &target).map_err(|e| LoadError::Repo(format!("Cannot rename directory …")))?;
  ```

- **Why it is wrong:** libdnf calls `dnf_remove_recursive(…, NULL)` / `dnf_ensure_file_unlinked(…, NULL)` and ignores both. The `Drop` guard is a temporary directory's cleanup (the explain text itself names drop guards as intentional); there is no caller to report to from `drop`, and the real outcome (the download) was already returned. The other removal clears the way for a `create`/`rename` whose own error is what dnf reports ("Cannot create directory", "Cannot rename directory"), so a failed removal is still reported, by the next step, with libdnf's message. Same family as #67 (`error-path-cleanup`): a removal inside `impl Drop`, or in a helper each of whose calls is followed by a fallible create/rename of the same path whose error propagates, could rank below the gate.
- **Waived meanwhile:** the waivers `--suggest-waivers` prints, reason `cleanup as libdnf's Finalizer / dnf_remove_recursive(…, NULL) — unruster FIELD_REPORTS 2026-12-09 #76`, above each of the three lines in rdnf5.
- **Resolution (0.1.116):** two shapes, hidden in `audit`. A removal in `fn drop` of an `impl Drop for …` is the new benign family `drop-cleanup`. A helper each of whose calls is followed (past `let`s, and also from inside an `if` with no `else`) by a statement that creates or renames a path and propagates its failure with `?` is a cleanup helper, so its removals are `error-path-cleanup` as in #67. rdnf5's three rows drop to 0.30. Test: the swallows fixture's `TmpGuard::drop`, `remove_any` and `replace_repo`.

### 2026-12-09 #77 — error-swallows (effect): an `extern "C"` write callback that returns 0 on `Err(_)` gates at 0.90, though returning 0 is how the failure reaches curl — rdnf5   [fixed in 0.1.116]

- **Version:** `unruster 0.1.115`
- **Command:** `unruster audit --gating-only`, from `~/projects/rdnf5`
- **Row:** `error-swallows	match-err-wild	0.90	mutation	crates::rdnf-repo::download::write_cb	crates/rdnf-repo/src/download.rs:174`
- **Code:**

  ```rust
  /// `lr_writecb`: the bytes curl received, written to the target's file.
  unsafe extern "C" fn write_cb(ptr: *mut c_char, size: usize, nmemb: usize, data: *mut c_void) -> usize {
      // …
      match xfer.file.write_all(bytes) {
          Ok(()) => nmemb,
          Err(_) => 0,
      }
  }
  ```

- **Why it is wrong:** for `CURLOPT_WRITEFUNCTION`, returning fewer bytes than given *is* the error report: curl aborts the transfer with `CURLE_WRITE_ERROR`, which librepo (and rdnf5) turn into the transfer's failure and message. Nothing is swallowed; a callback cannot return a `Result` across the C boundary. An `Err(_)` arm returning `0`/`-1`/a literal from an `extern "C" fn` is the C side's error channel and could rank below the gate (as `match-err-return` does for an arm that returns an error).
- **Waived meanwhile:** the waiver `--suggest-waivers` prints, reason `returning 0 is curl's write-error report — unruster FIELD_REPORTS 2026-12-09 #77`, above `crates/rdnf-repo/src/download.rs:174` in rdnf5.
- **Resolution (0.1.116):** an `Err(_)` arm whose value is a failure sentinel (a literal, a null pointer or a SCREAMING constant, bare, in a block or returned) inside an `extern "…"` fn is `returns-sentinel`, as #51's `let … else` form already is; hidden in `audit`. rdnf5's `write_cb` drops to 0.30. Test: the swallows fixture's `write_cb`.

### 2026-12-09 #78 — error-swallows (effect): a failed read whose fallback is the translated C's defined answer, acted on by the next statement, gates at 0.55–0.60 — rdnf5   [fixed in 0.1.116, in part]

- **Version:** `unruster 0.1.115`
- **Command:** `unruster audit --gating-only`, from `~/projects/rdnf5`
- **Row:** `error-swallows	.ok	0.55	io	crates::rdnf-repo::remote::imp::download_repo	crates/rdnf-repo/src/remote.rs:524`, `error-swallows	.ok	0.55	io	crates::rdnf-core::repo::countme_flag	crates/rdnf-core/src/repo.rs:460`, `error-swallows	.unwrap_or_default	0.60	io	crates::rdnf-core::repo::is_in_sync	crates/rdnf-core/src/repo.rs:687`
- **Code:**

  ```rust
  // librepo's prepare_repo_download_targets: realpath(destdir), NULL fails the prefix check
  let dest_real = std::fs::canonicalize(&st.destdir).ok();
  // …
  let inside = match (&dest_real, parent) {
      (Some(dest), Some(Ok(dir))) => dir.to_string_lossy().starts_with(dest.to_string_lossy().as_ref()),
      _ => false,
  };
  if !inside { return Err(format!("Invalid path: {href}")); }

  // libdnf's addCountmeFlag: std::ifstream(fname) >> …; a missing cookie keeps the defaults
  read_cookie(std::fs::read_to_string(&fname).ok().as_deref(), &mut values);

  // libdnf's isMetalinkInSync: std::ifstream(repomdFn).readsome(…); unreadable means no bytes
  let data = std::fs::read(repomd_fn).unwrap_or_default();
  ```

- **Why it is wrong:** each fallback is what the C code defines for that failure, and the next statement acts on it: `None` from `canonicalize` makes the function return `Err("Invalid path: …")` (the error is not dropped, it is the result); `None` for the cookie is read by `read_cookie`, whose doc says a missing file keeps libdnf's defaults (a first run has no cookie); an unreadable `repomd.xml` hashes as no bytes, so the checksum mismatches and the repository is downloaded, as libdnf does. An `.ok()` whose `Option` is matched and whose `None` arm returns `Err` (or is passed to a fn taking `Option<…>`), could rank as `match-err-return`; a read's `unwrap_or_default()` feeding a comparison is a decode-class fallback.
- **Waived meanwhile:** the waivers `--suggest-waivers` prints, reason `the C code's defined answer for an unreadable file — unruster FIELD_REPORTS 2026-12-09 #78`, above each of the three lines in rdnf5.
- **Resolution (0.1.116, in part):** an `.ok()` passed (as is, or through `.as_deref()`/`.as_ref()`) as an argument that every declaration of the called workspace fn types `Option<…>` is the new benign family `passed-as-absent`, hidden in `audit`: rdnf5's `countme_flag` (`repo.rs:460`) drops to 0.20. Test: the swallows fixture's `countme_flag`. The other two stay on their waivers: `canonicalize(…).ok()` bound to a local whose `None` later makes the fn return `Err`, and `fs::read(…).unwrap_or_default()` feeding a checksum, each need the value followed through later statements to tell them from a lost failure, which this check does not do; a waiver naming the C code's answer is the right record for them.

### 2026-12-09 #79 — error-swallows (effect): best-effort writes the translated code never checks — a progress meter's terminal output, a counter cookie — gate at 0.90, while `let _ = writeln!(stdout)` is hidden — rdnf5   [fixed in 0.1.116, in part]

- **Version:** `unruster 0.1.115`
- **Command:** `unruster audit --gating-only`, from `~/projects/rdnf5`
- **Row:** `error-swallows	let-_	0.90	mutation	crates::rdnf::progress::MultiFileProgressMeter::message	crates/rdnf/src/progress.rs:143`, `error-swallows	let-_	0.90	mutation	crates::rdnf-core::repo::countme_flag	crates/rdnf-core/src/repo.rs:499`
- **Code:**

  ```rust
  /// `message`: written and flushed.
  fn message(&self, msg: &str) {
      let _ = match self.sink {
          Sink::Stdout => { let mut out = std::io::stdout().lock(); out.write_all(msg.as_bytes()).and_then(|()| out.flush()) }
          Sink::Stderr => { let mut err = std::io::stderr().lock(); err.write_all(msg.as_bytes()).and_then(|()| err.flush()) }
      };
  }

  // libdnf's addCountmeFlag: std::ofstream(fname) << COUNTME_VERSION << " " << epoch << …; (unchecked)
  let _ = std::fs::write(&fname, format!("{VERSION} {epoch} {win} {budget}"));
  ```

- **Why it is wrong:** the same crate's `out()` (`let _ = writeln!(std::io::stdout().lock(), …)`) is not a row, but writing the same terminal through `write_all` + `flush` is a 0.90 "mutation": a progress bar's output to the terminal is the same effect, and has nobody to report to. The cookie is libdnf's `std::ofstream <<`, whose failure libdnf never checks: it only rate-limits a statistics flag, and reporting a failure would add output dnf does not print. Terminal writes (`stdout()`/`stderr()` handles) could share the `writeln!` family's treatment; for a best-effort file write, which the tool cannot tell from a lost effect, the waiver is the right tool, but then this is a rank question: a `let _ =` of `fs::write` to a path under a fn whose doc names it a cookie/cache/counter could rank below the gate.
- **Waived meanwhile:** the waivers `--suggest-waivers` prints, reasons `terminal output, as dnf's progress meter — unruster FIELD_REPORTS 2026-12-09 #79` and `libdnf never checks the countme cookie write — unruster FIELD_REPORTS 2026-12-09 #79`, above each line in rdnf5.
- **Resolution (0.1.116, in part):** a `let _ =` of an expression that calls `stdout()`/`stderr()` and otherwise only locks, writes, flushes and chains (`and_then`, `as_bytes`) is the new benign family `terminal-write`, hidden in `audit`, as `writeln!(stdout)` already is: rdnf5's `MultiFileProgressMeter::message` drops to 0.30. Test: the swallows fixture's `message`. The countme cookie's `let _ = fs::write(…)` stays on its waiver, as the report itself suggests: an unchecked file write is the class this check exists for, and nothing in the code tells this one apart.

### 2026-12-09 #80 — scope (production): a test-harness crate that nothing depends on (its library used only by its own `tests/` and a test-only binary) is scanned as production, and its harness code gates; a repository has no way to declare it test support — fleetpicket   [fixed in 0.1.117]

- **Version:** `unruster 0.1.115`
- **Command:** `unruster audit --gating-only`, from `~/projects/fleetpicket` (in `buildtools/check.sh`)
- **Row:** ten rows in `crates/rig`, among them
  `error-swallows	.ok	0.80	mutation	crates::rig::Daemon::drop	crates/rig/src/lib.rs:77`,
  `error-swallows	match-err-wild	0.65	io	crates::rig::proxy::pump	crates/rig/src/proxy.rs:139`,
  `error-swallows	let-else-ok	0.55	io	crates::rig::proxy::accept	crates/rig/src/proxy.rs:105`,
  `panics	.expect	0.55	decode	crates::rig::Group::command	crates/rig/src/lib.rs:142`; the digest's `not scanned, as test-support crate(s):` names `fleetpicket-sim` and not `fleetpicket-rig`.
- **Code:** `crates/rig` (package `fleetpicket-rig`) is fleetpicket's process rig (its DESIGN_THOUGHTS D44): it runs real daemons as processes for its own integration tests in `crates/rig/tests/`, which the repository counts as a test kind of their own. Its `Cargo.toml` has `[dependencies] fleetpicket` and one `[[bin]] name = "fleetpicket-rigged" … test = false`, the daemon as the tests run it; no crate of the workspace names `fleetpicket-rig` in any dependency table. Smallest shape:
  ```toml
  # crates/harness/Cargo.toml
  [package]
  name = "harness"
  [[bin]]
  name = "harness-daemon"
  path = "src/bin/daemon.rs"
  [dependencies]
  app = { path = "../app" }
  ```
  with `src/lib.rs` holding `impl Drop for Daemon { fn drop(&mut self) { self.child.kill().ok(); } }` and `tests/it.rs` using it; `unruster audit --gating-only` gates the `.ok()`.
- **Why it is wrong:** the crate is test support by what it is — nothing in production reaches it, its only consumers are its own tests, and its binary exists only for them — but the rule of #50's resolution (a `[dev-dependencies]` edge, or a word of the name such as `test`, `mock`) sees neither, so its harness code is held to production's rules: `Drop` code that ends a process and closes sockets, a proxy that treats a failed read or accept as a closed connection, and `.expect` that fails the test, which is what a harness should do. The only way out today would be to rename the crate or invent a dev-dependency edge, which is reshaping correct code to dodge the tool. Expected, either: (a) a declaration the repository can make, e.g. `[package.metadata.unruster] role = "test-support"` in the crate's `Cargo.toml`, honoured by every scope and named in the digest like `fleetpicket-sim`; or (b) a crate that no other package depends on and whose library is used only by its own `tests/`, `benches/` and binaries marked `test = false`, read as test support. (a) is explicit and cannot misclassify a real leaf binary crate, so it seems the safer of the two.
- **Waived meanwhile:** the seven rows that are harness code doing what a harness does carry the `--suggest-waivers` line, reason naming this report; the dead-code row (`Group::stream`, used by the next tests) and two real swallows (`Group::found`'s and `Group::journal`'s, which hid every failure where only "not there" is expected) were fixed in the repository.
- **Resolution (0.1.117):** option (a). A package whose manifest says `[package.metadata.unruster] role = "test-support"` is test support in every scope and named in the digest's `not scanned, as test-support crate(s):`, like `fleetpicket-sim`. It is no root that production grows from, so its normal dependencies are still production when a root reaches them; a production crate that depends on it normally overrules the declaration. On a copy of fleetpicket with the seven #80 waivers stripped and the two lines added to `crates/rig/Cargo.toml`, the audit goes from 7 gating rows to 0. Tests: unit `a_crate_that_declares_itself_test_support_is`, `a_crate_declared_test_support_is_out_of_the_production_scan`.

### 2026-12-09 #81 — error-swallows (effect): a terminal write through a bound `stdout().lock()` (`let mut out = stdout().lock(); let _ = out.write_all(…); let _ = out.flush();`) gates at 0.90, while 0.1.116's `terminal-write` family hides the same write when `stdout()` is inside the `let _ =` — rdnf5   [fixed in 0.1.117]

- **Version:** `unruster 0.1.116`
- **Command:** `unruster audit --gating-only`, from `~/projects/rdnf5`
- **Row:** `error-swallows	let-_	0.90	mutation	crates::rdnf::confirm::ucd_input	crates/rdnf/src/confirm.rs:83` and the same at `:84`
- **Code:**

  ```rust
  /// dnf's `ucd_input(msg)`: `print(msg, end='')`, then `input()`, which flushes stdout.
  fn ucd_input(msg: &str) -> Input {
      let mut out = std::io::stdout().lock();
      let _ = out.write_all(msg.as_bytes());
      let _ = out.flush();
      drop(out);
      // … read a line from fd 0
  }
  ```

- **Why it is wrong:** this is the effect #79's resolution made benign — a prompt written to the terminal, with nobody to report a failure to (the Python it translates ignores it too) — spelled with the lock bound to a local first, the ordinary way to write and then flush the same handle. The `terminal-write` family looks for `stdout()`/`stderr()` inside the swallowed expression, so the binding hides the handle's origin; following a local that is initialised from `stdout()`/`stderr()` (`.lock()` included) would cover it.
- **Waived meanwhile:** the waiver `--suggest-waivers` prints, reason `a prompt to the terminal, as dnf's ucd_input — unruster FIELD_REPORTS 2026-12-09 #81`, above both lines in rdnf5.
- **Resolution (0.1.117):** the visitor remembers, per fn, the locals bound to a terminal handle (`stdout()`, `stderr()`, either `.lock()`ed), and `terminal-write` counts a write, flush or `write_fmt` through one of them; any later binding of the name ends it. rdnf5's two `ucd_input` rows drop to 0.30. Test: the swallows fixture's `ucd_input`.

### 2026-12-09 #82 — error-swallows (effect): a best-effort cleanup helper (`let _ = fs::remove_dir_all` / `remove_file`, doc "errors ignored") rises from 0.30 to 0.90 when it gains a caller in a retry path, though its own code is unchanged; and the unlink of a just-created `mkstemp` file gates at 0.90 — rdnf5   [fixed in 0.1.117]

- **Version:** `unruster 0.1.116`
- **Command:** `unruster audit --gating-only`, from `~/projects/rdnf5`
- **Row:** `error-swallows	let-_	0.90	mutation	crates::rdnf-core::repo::remove_any	crates/rdnf-core/src/repo.rs:739` (and `:741`), `error-swallows	let-_	0.90	mutation	crates::rdnf-core::repo::retrieve	crates/rdnf-core/src/repo.rs:637`
- **Code:**

  ```rust
  /// `dnf_remove_recursive`, `dnf_ensure_file_unlinked`: errors ignored.
  fn remove_any(path: &Path) {
      if path.is_dir() && !path.is_symlink() {
          let _ = std::fs::remove_dir_all(path);
      } else {
          let _ = std::fs::remove_file(path);
      }
  }

  // the new caller: libdnf's lrHandlePerform, `dnf_remove_recursive((destDirectory + "/repodata").c_str(), NULL)`
  loop {
      match perform() {
          Ok(f) => return Ok(f),
          Err(e) if e.code == Code::BadGpg && !bad_gpg => {
              bad_gpg = true;
              import_repo_keys()?;
              remove_any(&destdir.join("repodata"));
          }
          Err(e) => return Err(e.into()),
      }
  }

  // libdnf's retrieve: `fd = mkstemp(tmpKeyFile); unlink(tmpKeyFile);` (unchecked)
  let fd = unsafe { libc::mkstemp(template.as_mut_ptr().cast()) };
  let _ = std::fs::remove_file(&name);
  ```

- **Why it is wrong:** at the previous commit `remove_any`, byte for byte the same, scored 0.30 (`unruster error-swallows`); adding either of the two retry-path callers alone (the other one is in `loadCache`'s local-mode retry) makes both of its lines 0.90, and removing both brings them back to 0.30 — a row's score moves with code the row does not point at, and nothing in the output says why, so the reader cannot see what to fix. The helper's swallow is the translation of a C call that passes `NULL` for its `GError` on purpose; if the caller context is meant to matter, the row should name the caller that raised it. The `remove_file` right after `mkstemp` is the "unlinked temp file" idiom: the file vanishes when the descriptor closes, and a failed unlink only leaves a temp file behind — a cleanup, like the helper at 0.30.
- **Waived meanwhile:** the waivers `--suggest-waivers` prints, reasons `libdnf's dnf_remove_recursive(…, NULL), unchecked — unruster FIELD_REPORTS 2026-12-09 #82` and `libdnf's unlink of its mkstemp key file, unchecked — unruster FIELD_REPORTS 2026-12-09 #82`, above the three lines in rdnf5.
- **Resolution (0.1.117):** two shapes. A call statement in an `Err(…)` arm of a `match` that is a statement of a `loop`, where the arm does not diverge, is now counted as an error-path call: the loop retries the operation, whose own failure is what it reports. So a removal helper whose callers are retries (as well as #67's `Err`-returning blocks and #76's create/rename) stays `error-path-cleanup`; rdnf5's `remove_any` is back at 0.30 with both retry callers in place. A removal in a fn that has already called `mkstemp`/`mkostemp`/`mkstemps` is the new benign family `unlinked-temp`; rdnf5's `retrieve` drops to 0.30. Both are hidden in `audit`. The helper's score still depends on its callers by design, since a removal helper called on the success path is the lost effect this check exists for; naming the caller that raised it is not done yet. Tests: the swallows fixture's `clear_repodata`/`fetch_with_keys` and `key_file`.

### 2026-12-09 #83 — enum-coverage: a match on `module::Edit::X` (a generated enum of another crate, its module imported by `use`) is measured against the bare `Edit` the file imports from its own crate, and gates at 0.89 — Sonzor   [fixed in 0.1.118]

- **Version:** unruster 0.1.117
- **Command:** `unruster audit --gating-only`, from the repository root (`~/projects/Sonzor`)
- **Row:** `enum-coverage	Edit	0.89	8/9	Add,ClearUpcoming,KeepPlaying,Move,Remove,Repeat,ReplaceUpcoming,Shuffle	Station	Server/Bandstand/src/services/queue.rs:334	Server::Bandstand::services::queue::Queues::edit_queue`
- **Code:** `Server/Bandstand/src/services/queue.rs:334`: `match request.edit { Some(edit_queue_request::Edit::Remove(r)) => Edit::Remove(…), … }`, where `edit_queue_request` comes from `use sz_proto::sonzor::queue::v1::{…, edit_queue_request, …}` (prost code, generated at build time) and the bare `Edit` from `use crate::cloud_queue::{self, Edit, …}`. Smallest reproduction (a workspace crate `gen` whose `lib.rs` is `include!(concat!(env!("OUT_DIR"), "/gen.rs"))`, its `build.rs` writing `pub mod edit_request { pub enum Edit { A(u8), B(u8), C(u8), D(u8), E(u8), F(u8), G(u8), H(u8) } }`):

  ```rust
  mod model {
      pub enum Edit { A(u8), B(u8), C(u8), D(u8), E(u8), F(u8), G(u8), H(u8), Station(u8) }
  }
  mod services {
      use crate::model::Edit;
      use gen::edit_request;
      pub fn map(e: Option<edit_request::Edit>) -> Option<Edit> {
          let edit = match e {
              Some(edit_request::Edit::A(v)) => Edit::A(v),
              // … B to G the same …
              Some(edit_request::Edit::H(v)) if v > 9 => Edit::Station(v),
              Some(edit_request::Edit::H(v)) => Edit::H(v),
              None => return None,
          };
          Some(edit)
      }
  }
  ```

  gives `Edit 0.89 8/9 A,…,H Station src/main.rs:18 services::map`. The same match at the crate root (no `mod services`) is not reported.
- **Why it is wrong:** the match is on the proto's `edit_queue_request::Edit`, written with its module qualifier in every arm, and it covers all eight of its variants and `None`: rustc checks it exhaustive. The row scores it against `crate::cloud_queue::Edit` (nine variants, `Station` the one it lacks), which the arms only construct. The qualifier `edit_queue_request::` names a module the file imports from another crate, not the module the bare `Edit` comes from. Same family as #71/#73 (a name resolved by spelling), here the qualified path's first segment is ignored once the bare name resolves through a `use`. Expected: resolve a pattern's path from its first segment (`edit_queue_request` → `sz_proto::…::edit_queue_request`); when that enum can't be seen (generated into `OUT_DIR`), the site can't be scored and does not gate.
- **Waived meanwhile:** `// unruster: ok(enum-coverage/Edit::Station) 2026-12-09 — …` above `Server/Bandstand/src/services/queue.rs:334`.
- **Resolution (0.1.118):** a match site now records the module written before the enum in its variant paths (`edit_request` in `edit_request::Edit::A`; `self`, `super`, `crate` and `Self` say nothing), and each enum definition records the inline `mod` it sits in. A qualified site is scored only against a definition whose module (its inline `mod`, else its file's module) is that name; with none in the tree, as with prost's code generated into `OUT_DIR`, the site is read as exhaustive and makes no row. Sonzor's `queue.rs:334` row is gone on a copy with the waiver stripped; a qualifier naming a visible module is still scored against that module's enum. Test: `a_qualified_variant_path_is_scored_against_its_own_module`.

### 2026-12-09 #84 — waivers --orphaned: waivers in a crate declared `role = "test-support"` are never listed as orphaned, so the waivers #80's fix made redundant cannot be cleared by `--orphaned --remove --write` — fleetpicket   [fixed in 0.1.119]

- **Version:** unruster 0.1.118
- **Command:** from `/Users/alois/projects/fleetpicket`, after adding `[package.metadata.unruster] role = "test-support"` to `crates/rig/Cargo.toml`: `unruster waivers --orphaned` and `unruster waivers --orphaned --scope all`
- **Row:** default scope: `(0 of 4 waiver(s) shown; … 0 orphaned …)` (the rig's seven waivers are simply not counted); `--scope all`: `(0 of 11 waiver(s) shown; concepts=1, error-swallows=5, panics=5; … 0 orphaned …)`. `audit --gating-only` is clean and names `fleetpicket-rig` as not scanned.
- **Code:** the seven `// unruster: ok(… ) 2026-12-09 — … — unruster FIELD_REPORTS 2026-12-09 #80` lines at `crates/rig/src/proxy.rs:89,106,141` and `crates/rig/src/lib.rs:80,158,418,547`.
- **Why it is wrong:** the waivers were added only because the crate was scanned as production (#80). With the declaration the gate never scans the crate, so they earn nothing in the gate; the default scope drops them from the count instead of listing them as orphaned, and `--scope all` scans the crate and finds them still suppressing rows. The resolution note of #80 says `waivers --orphaned --remove --write` clears them; it clears nothing. A waiver in a test-support crate that names a report fixed by that crate's declaration (or any waiver in a crate the gate never scans) should be listed as orphaned.
- **Waived meanwhile:** nothing; the seven waivers stay until the tool lists them.
- **Resolution (0.1.119):** `waivers` in the production scope now builds its ledger from the scanned files *and* the files the scan left out as test-support crates (by a `role = "test-support"` declaration, a dev-only edge, or the name); files under `tests/` or named `tests.rs` are not added. The battery never scans those crates, so their waivers suppress nothing and list as orphaned, removable by `--orphaned --remove --write`. Every other command still reads waivers only from the files it scanned. On fleetpicket, `waivers --orphaned` now lists the seven rig waivers (`7 orphaned … 7 suppress nothing at all`) while `audit --gating-only` stays at 0. Test: `waivers_left_in_a_crate_declared_test_support_are_orphaned`.

### 2026-12-09 #85 — scope (production): a crate with a binary of its own (`src/main.rs`) is demoted to test support, and drops out of the gate, as soon as another crate names it in `[dev-dependencies]` — pg_vitess   [fixed in 0.1.120]

- **Version:** `unruster 0.1.119`
- **Command:** `unruster audit --gating-only`, from `~/projects/pg_vitess`
- **Row:** the summary line changes from `not scanned, as test-support crate(s): pgv-sim, pgv-testkit` to `not scanned, as test-support crate(s): pgv-sim, pgv-sql-gen, pgv-testkit`, and the advisory count falls from 1832 to 1527 (two waivers in `pgv-sql-gen` stop counting).
- **Code:** `crates/sql-gen/` is `pgv-sql-gen`, the build tool with `src/main.rs` (`cargo run -p pgv-sql-gen` writes the generated parser and catalog tables committed to the tree) and a library. Nothing depended on it, so it was a root, hence production. The change that adds `[dev-dependencies] pgv-sql-gen = { path = "../sql-gen" }` to `crates/catalog/Cargo.toml` (its test T-BLD-001 calls `pgv_sql_gen::outputs` to prove the committed tables are what the generator writes) makes it a non-root that production does not reach, named by a dev edge: test support by rule 3 of `src/workspace.rs`.
- **Why it is wrong:** a package with a binary target is a deliverable of its own, a root whatever else depends on it: what it ships is its binary, which no dev edge describes. A test that uses a tool's library to check the tool's output is the tool's evidence, not a reason to stop scanning the tool. As it stands, adding one test in one crate silently removes another crate from every gate, the failure mode `workspace.rs` itself names ("silently dropping files from a production scan").
- **Waived meanwhile:** nothing (a miss: it waits for the fix).
- **Resolution (0.1.120):** a package with a binary target (a `[[bin]]` table, `src/main.rs` or `src/bin/`) is now a root of the graph whatever depends on it, so production grows from it and a `[dev-dependencies]` edge alone cannot demote it. A binary package that declares `role = "test-support"` (#80's process rig) or whose name says test support is not made a root and is classified as before. On pg_vitess the digest is back to `pgv-sim, pgv-testkit` and `pgv-sql-gen` is scanned (0 gating); fleetpicket still leaves out `fleetpicket-rig` and `fleetpicket-sim`. Tests: unit `a_crate_with_a_binary_is_a_root_whatever_dev_depends_on_it`, `a_crate_with_a_binary_stays_production_under_a_dev_edge`.

### 2026-12-09 #86 — callers (qualified path, default scope): `callers tq_auth::derived` returns only the bare `derived(…)` calls inside tq-auth's own tests and misses the four production sites that spell out `tq_auth::derived(…)`; its note claims the opposite — TorqStead   [fixed in 0.1.121]

- **Version:** `unruster 0.1.119`
- **Command:** `unruster callers tq_auth::derived`, from `~/projects/TorqStead/Server` (default scope, which includes tests for a usage query)
- **Row:** `` note: `tq_auth::derived` matched 5 site(s), but 9 site(s) call something named `derived` — a call site records the callee as written, so the qualified form sees only the sites that spell the path out. `callers derived` shows all 9. `` followed by five rows, all `Toolbox::tq-auth::tests::a_derived_token_is_the_same_each_time_and_only_for_its_key	derived	resolved	Toolbox/tq-auth/src/lib.rs:197` … `:214`
- **Code:** the four production calls, each written `tq_auth::derived(…)`: `Chassis/src/domain/receipt.rs:28`, `Chassis/src/services/keybox.rs:101`, `Chassis/src/services/wallet.rs:88` and `:98`. The five matched calls are bare `derived(…)` inside `mod tests` of `Toolbox/tq-auth/src/lib.rs`.
- **Why it is wrong:** the qualified form returns exactly the sites that do *not* spell the path out and drops the ones that do, the reverse of its own note. `unruster callers tq_auth::derived --scope production` lists the four production sites correctly, so the defect is in how the `all` scope merges test and production sites for a qualified query. Seen the same way on `callers tq_auth::verify_code` (misses `Chassis/src/services/staff.rs:139`) and `callers tq_auth::normalize_claim_code` (misses `Chassis/src/services/device.rs:99` and `Chassis/src/services/edge.rs:34`); `callers tq_auth::hash` is right. A caller survey before a change (here, fleetcrypt's compatibility capture) trusts this list and misses every production use.
- **Waived meanwhile:** nothing (a wrong answer from a query, not a gating row).
- **Resolution (0.1.121):** two faults together. The comparison of a written path with the item's path read the package directory's `tq-auth` and the code's `tq_auth` as different names, so `tq_auth::derived(…)` counted as naming *another* item and the item-resolved set kept only the bare calls inside tq-auth. And that set then *replaced* the textual matches whenever it was larger, which is why `--scope production` (no tests, so smaller) was right. Paths now compare with hyphens read as underscores (and an ambiguous name resolves by whole segments the same way), and the two sets are merged. On TorqStead `callers tq_auth::derived` lists 9 sites (the four production ones plus the five test calls), `verify_code` includes `staff.rs:139`, `normalize_claim_code` includes `device.rs:99` and `edge.rs:34`, and `hash` is unchanged. Test: `a_qualified_query_through_a_hyphenated_package_keeps_every_site`.

### 2026-12-09 #87 — callers (closing note): `callers tq_auth::mac` says every caller is outside `Chassis::media`, the module of a different, private `mac`, not of the function asked about — TorqStead   [fixed in 0.1.121]

- **Version:** `unruster 0.1.119`
- **Command:** `unruster callers tq_auth::mac`, from `~/projects/TorqStead/Server`
- **Row:** `` (note: every caller is outside `Chassis::media`, across 4 module(s). If the question is what removing that module would cost rather than what this one fn is worth, `module-uses Chassis::media` gives the whole surface — …) ``
- **Code:** `tq_auth::mac` is `pub fn mac` in `Toolbox/tq-auth/src/lib.rs`; `Chassis/src/services/media.rs` has its own private `fn mac`. The seven listed call sites are correct.
- **Why it is wrong:** the note names the module of the same-named private function, so its suggested `module-uses Chassis::media` answers a question about the wrong code. Expected: ``every caller is outside `Toolbox::tq-auth` `` and `module-uses Toolbox::tq-auth`, as `callers tq_auth::derived --scope production` correctly says for its sibling.
- **Waived meanwhile:** nothing.
- **Resolution (0.1.121):** the note took the first indexed item of the bare name; it now takes the item the query resolved to, or the only one of that name, and prints nothing when it cannot tell. With #86's fix `callers tq_auth::mac` resolves to `Toolbox::tq-auth::mac` and also lists its bare call inside `tq_auth::derived` (`Toolbox/tq-auth/src/lib.rs:71`, missed before), so not every caller is outside the module and the note is, correctly, no longer printed. Test: the second half of `a_qualified_query_through_a_hyphenated_package_keeps_every_site`.

### 2026-12-09 #88 — error-swallows (`.ok`): a read whose error selects a documented fallback (`fs::read_to_string(p).ok().and_then(parse).unwrap_or_else(|| default)`) gates at 0.55 as an `io` swallow, though the error is not lost: it picks the value the function's doc names — rdnf5   [fixed in 0.1.121]

- **Version:** `unruster 0.1.119`
- **Command:** `unruster audit --gating-only`, from `~/projects/rdnf5`
- **Row:** `error-swallows	.ok	0.55	io	crates::rdnf-core::history::getloginuid	crates/rdnf-core/src/history.rs:44`
- **Code:**

  ```rust
  /// `misc.getloginuid()`: the audit login uid from `/proc/self/loginuid` (4294967295 when it is
  /// unset), else the real uid.
  pub fn getloginuid() -> u32 {
      std::fs::read_to_string("/proc/self/loginuid")
          .ok()
          .and_then(|data| data.trim().parse::<u32>().ok())
          // SAFETY: getuid cannot fail.
          .unwrap_or_else(|| unsafe { libc::getuid() })
  }
  ```

- **Why it is wrong:** this is dnf's `_getloginuid` (`try: open("/proc/self/loginuid") … except (IOError, ValueError): return os.getuid()`): a missing or unparsable file is not a failure to report but the case the fallback exists for, and the doc says so ("else the real uid"). The chain ends in `unwrap_or_else(<value>)` in the same expression, so nothing is silently dropped: the `Err` becomes the documented default, which is the shape of a deliberate fallback rather than of a lost effect (a read, no mutation). A `.ok()` whose `Option` is consumed by `unwrap_or`/`unwrap_or_else`/`unwrap_or_default` (directly or through `and_then`/`map`) within the same expression could rank below the gate, or join a benign "fallback" family, as #79's `terminal-write` did for terminal output.
- **Waived meanwhile:** the waiver `--suggest-waivers` prints, reason `the error selects dnf's fallback, the real uid — unruster FIELD_REPORTS 2026-12-09 #88`, above `crates/rdnf-core/src/history.rs:44` in rdnf5.
- **Resolution (0.1.121):** a new benign family, `documented-fallback`, hidden in `audit` like `terminal-write`. It covers a fallback (`.unwrap_or_else`/`.unwrap_or`/`.unwrap_or_default`, or a `.ok()` whose `Option` the same chain ends in one, through `and_then`/`map`/`filter`/`or_else`/…) that is the **tail expression** of a fn whose doc states a fallback ("else", "otherwise", "falls back", "fallback", "defaults to"). The tail requirement keeps it to the fn's stated answer: a first draft that took the whole body also cleared `is_in_sync`'s `.unwrap_or_default` in rdnf5, 40 lines into an 88-line fn whose doc says "else" of something else. A fallback no doc states still gates as before, since a substituted value is the shape the ranking's confirmed bugs had. On rdnf5 with waivers ignored, the gating swallows go from 4 to 3 (only `getloginuid` leaves); no other repository's count moves. Tests: the `login_uid` fixtures and their two negatives in the swallows test.

### 2026-12-09 #89 — doc-drift (`panics-doc-unbacked`): a `# Panics` section is called unbacked when the panic is reached through a callee that unruster resolves only partly — a method call on a field (`self.key.sign(…)`) or an associated fn of another type two or more calls deep (`Key32::generate()` → `random::array()` → `random::fill`'s `panic!`) — fleetcrypt   [fixed in 0.1.122]

- **Version:** `unruster 0.1.119` (installed); reproduced with the 0.1.120 build in `target/release`
- **Command:** `unruster audit --gating-only`, from `/Users/alois/projects/fleetcrypt`
- **Row:** `doc-drift	panics-doc-unbacked	0.80	src/jwt.rs:150	jwt::ProviderToken::token	documents a ``# Panics`` section over a body with no panic, index, or assertion site` and the same for `jwt::SessionKey::generate` at `src/jwt.rs:194`
- **Code:**

  ```rust
  pub struct Es256Key { /* … */ }
  impl Es256Key {
      pub fn sign(&self, claims: &Value) -> String {
          encode(/* … */).unwrap_or_else(|_| panic!("ES256 signing failed")) // a panic site
      }
  }
  pub struct ProviderToken { key: Es256Key, /* … */ }
  impl ProviderToken {
      /// # Panics
      /// If the operating system's random number generator fails.
      pub fn token(&self, now: i64) -> String {
          self.key.sign(&claims) // reaches Es256Key::sign's panic!
      }
  }

  impl SessionKey {
      /// # Panics
      /// If the operating system's random number generator fails.
      pub fn generate() -> Self { Self(Key32::generate()) } // Key32::generate → random::array → random::fill: panic!
  }
  ```

  `unruster callees ProviderToken::token` lists the call as `.sign` (receiver type not resolved); `unruster callees SessionKey::generate` resolves `Key32::generate`, but the check still finds no panic below it. Meanwhile `WebhookSecret::generate`, which calls `random::array()` directly, is not flagged — so the check follows some callees and not others.
- **Why it is wrong:** both functions can panic exactly as documented, through a callee in the same crate whose own docs carry the `# Panics` section. The crate's rule (ARCHITECTURE §6) is that every public function that can panic says so; removing the section to satisfy the row would make the docs wrong.
- **Still in 0.1.121**, with a third case: `cms::sign_detached` (`src/cms.rs`) calls `signer.sign(&to_sign)` (a method on a `&CmsSigner` parameter), whose body calls `rng_failed()`, a private `fn rng_failed() -> ! { panic!(…) }`. Gating row: `doc-drift	panics-doc-unbacked	0.80	src/cms.rs:248	cms::sign_detached`.
- **Waived meanwhile:** the `--suggest-waivers` lines, reason `unruster FIELD_REPORTS 2026-12-09 #89`, above `src/jwt.rs` `ProviderToken::token` and `SessionKey::generate`, and `src/cms.rs` `sign_detached`.
- **Resolution (0.1.122):** the check asked one question of a body's callees: is *every* fn of that name able to panic, on its own? So a panic two calls down never counted, and neither did one behind a name like `sign` (five declarations in fleetcrypt) or `generate` (four). It now builds the tree's call graph and propagates panic-reach to a fixpoint. A call is tied to its declaration where the code says which: `Key32::generate()`, `Self::f()`, a method on `self`, on a field of `self` (`self.key.sign(…)` with `key: Es256Key`, through `&`, `Box`, `Arc`, `Rc`), or on a typed parameter (`signer: &CmsSigner`). A call it cannot tie to one still counts by name, as before, so no section that was backed loses its backing. On fleetcrypt with waivers ignored, the three rows (`ProviderToken::token`, `SessionKey::generate`, `cms::sign_detached`) are gone. A field whose type's `sign` cannot panic still leaves its section unbacked. Test: unit `a_panic_reached_through_a_typed_receiver_or_two_calls_down_is_backed`.

### 2026-12-09 #90 — divergence (`scope`): a write-only helper is paired with the statement-level dispatcher that calls it only for writes, and gates at 0.48 for not handling `SelectStmt` — pg_vitess   [fixed in 0.1.123]

- **Version:** `unruster 0.1.122`
- **Command:** `unruster audit --gating-only`, from `~/projects/pg_vitess`
- **Row:** `divergence	Node	0.48	scope	SelectStmt	crates::plan::route::Planner::write	crates/plan/src/route.rs:635	crates::plan::route::plan [5/223]	crates/plan/src/route.rs:316` (and the same at `:648`, the second match of the same fn)
- **Code:** `crates/plan/src/route.rs`, in short:

  ```rust
  pub fn plan(statement: &Node, …) -> Plan {
      …
      let summary = match statement {
          Node::SelectStmt(s) => planner.select(s, None).0,
          Node::InsertStmt(_) | Node::UpdateStmt(_) | Node::DeleteStmt(_) | Node::MergeStmt(_) => {
              planner.write(statement)
          }
          _ => Summary::default(),
      };
  }

  impl Planner<'_> {
      /// `INSERT`, `UPDATE`, `DELETE`, `MERGE`.
      fn write(&mut self, statement: &Node) -> Summary {
          let (with, target) = match statement {
              Node::InsertStmt(s) => …, Node::UpdateStmt(s) => …,
              Node::DeleteStmt(s) => …, Node::MergeStmt(s) => …,
              _ => return Summary::default(),
          };
          …
          match statement { /* the same four */ _ => {} }
      }
  }
  ```

- **Why it is wrong:** `write` is not a sibling of `plan` but its callee for exactly the
  four write variants: both of its call sites (`plan`'s arm above, and a data-modifying
  `WITH` guarded by `!matches!(query, Node::SelectStmt(_))`) hand it only writes, and
  its doc says so. The variant it "misses" is the one its caller routes elsewhere. A
  free fn and a method of another role sharing no name word, where one calls the other
  from the arm that names exactly the callee's variant set, should not pair (or at
  least not gate).
- **Waived meanwhile:** the line `--suggest-waivers` prints, above both matches of
  `Planner::write` (`crates/plan/src/route.rs`).
- **Resolution (0.1.123):** a pair is skipped when the lean side's fn is the rich side's delegate. Every arm of the rich match that hands the matched value to that fn (the scrutinee, or a binding of the arm's pattern, as an argument: `planner.write(statement)` in `match statement`) names nothing but variants the lean side handles. Then the variants the lean side lacks are routed elsewhere by the match that calls it. A helper reached from an arm naming a variant it does not handle (`Add | Sub | Mul => arith(op)` where `arith` lacks `Mul`) still pairs. So does a call that reads something other than the matched value: a first draft without that condition also dropped four `Tok` pairs in `sql-gen/src/cdecl.rs`, where `top` calls `self.typedef()`, which reads the *next* token. The check runs last, only on pairs that would be reported, and reads each file's matches once. On pg_vitess with waivers ignored, the two `Planner::write` rows are the only change. Test: `a_delegate_called_only_for_its_own_variants_is_no_divergence`.

### 2026-12-10 #91 — doc-drift (`panics-doc-unbacked`): a `# Panics` section is called unbacked when the panic is in a dependency (a git or registry crate), which unruster never reads — KeyMoot   [fixed in 0.1.123]

- **Version:** `unruster 0.1.122`
- **Command:** `unruster audit --changed-since HEAD`, from `/Users/alois/projects/KeyMoot/Server` (the same row gates `unruster audit --gating-only` from the repository root)
- **Row:** `doc-drift	panics-doc-unbacked	0.80	Keyring/keymoot-keys/src/lib.rs:86	Keyring::keymoot-keys::issue	documents a ``# Panics`` section over a body with no panic, index, or assertion site`
- **Code:**

  ```rust
  // Cargo.toml: fleetcrypt = { git = "https://github.com/rvmanager/fleetcrypt.git", tag = "v0.3.0" }
  use fleetcrypt::token::{self, KeyedPrefix};

  /// # Panics
  ///
  /// If the operating system's random number generator fails.
  pub fn issue(prefix: &'static str) -> Result<Issued, KeyError> {
      let minted = token::mint_keyed(&keyed_prefix(prefix)?); // fleetcrypt documents `# Panics` here
      Ok(Issued { /* … */ })
  }
  ```

  `fleetcrypt::token::mint_keyed` → `random::array` → `random::fill`, whose body panics; `mint_keyed`'s own rustdoc carries the same `# Panics` section.
- **Why it is wrong:** `issue` panics exactly as documented, through a function of a dependency. The dependency's source is on disk (`cargo metadata` gives each package's `manifest_path`, here under `~/.cargo/git/checkouts/fleetcrypt-…`), but the panic-reach graph of #89 covers only the tree being audited. Removing the section would hide a real change of contract from keymoot-keys' consumers (it used to return `KeyError::Random`). Every adopter of fleetcrypt (PLAN step 8) that wraps a minting or random call will hit this. Either follow calls into dependencies (their source, or at least their rustdoc `# Panics` sections), or count a call that resolves to a path outside the tree as possibly panicking, so a section above it is not called unbacked.
- **Waived meanwhile:** the `--suggest-waivers` line above `issue` in `Server/Keyring/keymoot-keys/src/lib.rs`, reason `unruster FIELD_REPORTS 2026-12-10 #91`.
- **Resolution (0.1.123):** a call whose path resolves, through the file's `use` lines, to a crate outside the tree now counts as possibly panicking: `token::mint_keyed(…)` with `use fleetcrypt::token::{self, …}`, or a bare `mint_keyed(…)` imported by name. This excludes `std`, `core`, `alloc` and the primitive types; the tree's own crates and modules are recognised by name. The dependency's source is not read, so this is "may panic". It backs the `# Panics` section of the fn that makes the call and is not propagated through the call graph: otherwise every section over a fn that reaches any dependency, however indirectly, would be backed. On KeyMoot with waivers ignored, the `issue` row is gone, and no other repository's count moves. Test: unit `a_direct_call_into_a_dependency_backs_a_panics_section` (a `std` call and a dependency call one helper down stay unbacked).

### 2026-12-10 #92 — scope (production) / panics (`.unwrap`): a file whose `mod` line carries `#[cfg(test)]` in the parent is read as production code, so the helpers of a test-only module gate — FleetCptn (vpsmanager)   [fixed in 0.1.124]

- **Version:** `unruster 0.1.122`
- **Command:** `unruster audit --gating-only`, from `/Users/alois/projects/FleetCptn` (the repository root)
- **Row:**

  ```text
  panics	.unwrap	0.65	decode	vpsmanager::compat::json	vpsmanager/src/compat.rs:22
  panics	.unwrap	0.60	io	vpsmanager::compat::json	vpsmanager/src/compat.rs:22
  ```

  `unruster inventory --name 'compat::*'` (default scope, from `vpsmanager/`) lists `compat::path`, `compat::json` and `compat::text` as production items.

- **Code:**

  ```rust
  // src/main.rs
  #[cfg(test)]
  mod compat;

  // src/compat.rs: no attribute of its own; `#[test]` functions and their helpers
  fn json(name: &str) -> Value {
      serde_json::from_str(&std::fs::read_to_string(path(name)).unwrap()).unwrap()
  }

  #[test]
  fn every_sha256_helper_gives_the_digest_it_gave() {
      let v = json("sha256.json");
      // …
  }
  ```

- **Why it is wrong:** the whole file is compiled only under `cfg(test)`: the attribute is on its `mod` declaration in `main.rs`, the usual way to keep a test-only module in a file of its own. `json` is a test helper, and its `unwrap` failing is the test failing. unruster takes an inline `#[cfg(test)] mod tests { … }` as test code and a `#[test]` function too, but not a file gated at its `mod` line, so every non-`#[test]` function of such a file is production to it. The same crate's `src/testutil.rs` (`#[cfg(test)] mod testutil;`) has carried a waiver for this since 2026-10-18.
- **Waived meanwhile:** the `--suggest-waivers` line above `compat::json` in `vpsmanager/src/compat.rs`, reason `unruster FIELD_REPORTS 2026-12-10 #92`.
- **Resolution (0.1.124):** the `mod` lines each file declares were already read before cfg stripping, to find orphan files; they now also record whether each one is compiled only for tests (`#[cfg(test)]` or another test attribute on the line, or inside an inline test module). A file every reaching `mod` line of which is gated, or that only gated files reach, is left out of the production scan with the new reason `TestGated`, as `tests.rs` is. A file some ungated line of an ungated file also reaches stays. The `waivers` ledger reads these files as it reads test-support crates (#84), so their old waivers list as orphaned. On FleetCptn, `compat.rs` and `testutil.rs` leave the scan (advisory 927 → 918, 0 gating) and `waivers --orphaned` lists both their waivers (the #92 one and testutil's from 2026-10-18) as suppressing nothing. Limit: under `--scope tests` the parent's line is not read, since production files are not parsed there, so such a file is in neither scope's scan except `--scope all`. Test: `a_file_behind_a_cfg_test_mod_line_is_out_of_the_production_scan`.

### 2026-12-10 #93 — waivers (`--orphaned --remove --write`): the closing lines give two different counts of the waivers left alone — pg_vitess   [fixed in 0.1.124]

- **Version:** unruster 0.1.123
- **Command:** `unruster waivers --orphaned --remove --write`, from `~/projects/pg_vitess` (13 waivers, 5 orphaned: 2 suppressing nothing, 3 suppressing only below audit's thresholds)
- **Row:** after the two removals, verbatim:
  `(note: not removed — 3 waiver(s) still suppressing findings below audit's thresholds were left alone — the reason still holds; `--include-below-audit` removes these too)`
  then `(2 waiver(s) removed; 1 left alone as still standing)`
- **Code:** the repository at commit 34bc698 (the two #90 waivers above `Planner::write`, `crates/plan/src/route.rs`, were the ones removed); the three below-threshold waivers are the other orphans `waivers --orphaned --include-below-audit` lists
- **Why it is wrong:** the same run says 3 waivers were left alone and, one line later, 1. Whichever count is meant (the 3 below-threshold orphans, or something else for the 1), the summary should agree with the note or say what the 1 is; as printed it reads as if one of the three was removed or lost.
- **Waived meanwhile:** nothing (a message, not a finding)
- **Resolution (0.1.124):** the closing line counted the *notes* about waivers held back, and one note speaks for every below-threshold waiver at once, so three of them counted as 1. It now counts waivers: each per-waiver note adds one, and the aggregate note adds the number it names. The run in the report now ends `(2 waiver(s) removed; 3 left alone as still standing)`. Test: `the_remove_summary_counts_waivers_left_alone_not_notes`.

### 2026-12-10 #94 — validation-drift: a function that calls `crate::query::describe::describe` by its full path becomes an "unchecked sibling" at 0.72 the moment any type elsewhere gains a method named `describe` — FleetCptn (vpsmanager)   [fixed in 0.1.125]

- **Version:** unruster 0.1.124
- **Command:** `unruster audit --gating-only`, from `~/projects/FleetCptn/vpsmanager` (the same row from `unruster validation-drift --min-score 0.55`)
- **Row:** verbatim:

  ```
  validation-drift	0.72	cli::*cmd*	src/cli.rs:1213	cli::cmd_describe	cli::cmd_apply  cli::cmd_render  cli::cmd_bootstrap  cli::cmd_retire  cli::cmd_net  cli::cmd_releases  cli::cmd_secrets_backup  cli::cmd_gate  cli::cmd_dns_apply  cli::cmd_mail  cli::cmd_secrets_unregistered  cli::cmd_secrets
  ```

  At commit a80c3fc the same command says `(0 unchecked sibling(s); 8 below --min-score 0.55; …)` and exits 0. `src/cli.rs` is unchanged between the two runs.

- **Code:** `src/cli.rs:1211`, unchanged:

  ```rust
  fn cmd_describe(cli: &Cli, offering: Option<&str>) -> Result<ExitCode> {
      let loaded = load(cli, &Offerings::All)?;
      let doc = crate::query::describe::describe(&loaded, &cli.fleet, offering)?;
      emit(cli.json, &doc)?;
      Ok(ExitCode::SUCCESS)
  }
  ```

  The row appears when a new, unrelated module holds this and nothing else (tried in a copy of the tree, `src/forbid.rs` replaced by these lines):

  ```rust
  pub struct P;
  impl P {
      pub fn describe(&self) -> String {
          String::new()
      }
  }
  ```

  With the method named `say` instead of `describe`, the row is gone again. `unruster callees cmd_describe` lists the callee as `crate::query::describe::describe` in both cases.

- **Why it is wrong:** whether `cmd_describe` checks anything did not change: its body, its callee and that callee's body are the same. The call names its callee by a full path, so a method `describe` on another type cannot be what it calls. It looks as if `cmd_describe` was counted as checked through its callee (`query::describe::describe` has guards), and that a second item of the same last name makes the callee ambiguous, after which the credit is dropped. A full path should resolve to the one item it names; and a row should not appear in a file nobody touched because another module gained a method. (In substance the function has nothing to check either: it takes no argument that can be wrong and prints the loaded fleet.)
- **Waived meanwhile:** the `--suggest-waivers` line above `cmd_describe` in `vpsmanager/src/cli.rs`, reason `unruster FIELD_REPORTS 2026-12-10 #94`. The method that set it off is `forbid::Present::describe` (vpsmanager N56).
- **Resolution (0.1.125):** as the report guessed. A fn is credited with a callee's check when the callee is named in its own scope or when *every* fn of the callee's last name validates, and the call was recorded by last name alone. A second `describe` (`forbid::Present::describe`) that validates nothing made the name ambiguous, and the credit went. A call written as a path of two or more segments (`crate::`, `self::`, `super::` stripped) is now also kept as that path, and resolves to the one fn whose path it ends on, by whole segments, with a package's hyphens read as underscores. That fn's check credits the caller whatever else shares its last name. A path to a fn that checks nothing credits nothing. On vpsmanager with waivers ignored, `validation-drift --min-score 0.55` goes from 1 unchecked sibling (`cmd_describe`) to 0. Test: `validation_drift_credits_a_check_reached_through_a_full_path`. Found while checking the release on other repositories: once siblings are credited, an unchecked one stands out more and scores higher, and KeyMoot's `Accounts::record_age_check_impl` rose from 0.63 to a gating 0.72. It does check its input, in a `match` arm (`AgeCheckMethod::Unspecified => return Err(…)`), which was never read as a guard. Such an arm now counts, except an `Err(e)`/`None` arm that hands a failure on (test `validation_drift_counts_a_match_arm_that_refuses_as_a_guard`).

### 2026-12-11 #95 — divergence (`scope`): the step function of a path through a tree is paired with the recursive walker that builds the paths, and gates at 0.45 for not handling the walker's leaf variant (`FuncCall`) — pg_vitess   [fixed in 0.1.126]

- **Version:** `unruster 0.1.125`
- **Command:** `unruster audit --gating-only`, from `~/projects/pg_vitess`
- **Row:** `divergence	Node	0.45	scope	FuncCall	crates::plan::merge::grouped::child	crates/plan/src/merge/grouped.rs:726	crates::plan::merge::grouped::Planner::router [4/223]	crates/plan/src/merge/grouped.rs:453`
- **Code:** `crates/plan/src/merge/grouped.rs`, in short:

  ```rust
  impl Planner<'_> {
      /// The router's expression for `node`, at `spot` (a root and a path of steps).
      fn router(&mut self, node: &Node, spot: &Spot) -> Result<Ex, Rejection> {
          match node {
              // A leaf: an aggregate ends the path, its spot is the call itself.
              Node::FuncCall(f) => match call(f, self.schema()) {
                  Call::Ours(how) => Ok(Ex::Column(self.aggregate(f, how, spot, None))),
                  …
              },
              Node::A_Expr(e) => self.operator(e, spot), // recurses with spot.child(0|1|1+i)
              Node::BoolExpr(b) => { /* self.router(arg, &spot.child(i)) for each arg */ }
              Node::NullTest(t) if !t.argisrow => { /* self.router(arg, &spot.child(0)) */ }
              _ => Err(Rejection::Expression),
          }
      }
  }

  /// The child of a node a step of a `Spot` goes to.
  fn child(node: &Node, step: usize) -> Option<&Node> {
      match node {
          Node::A_Expr(e) => …,
          Node::BoolExpr(b) => b.args.get(step)?.as_ref(),
          Node::NullTest(t) if step == 0 => t.arg.as_ref(),
          _ => None,
      }
  }

  fn descend<'n>(mut node: &'n Node, path: &[usize]) -> Option<&'n Node> {
      for &step in path { node = child(node, step)?; }
      Some(node)
  }
  ```

- **Why it is wrong:** `child` follows, in another execution's tree, the paths that
  `router` recorded; a path gains a step only where `router` recurses (`spot.child(…)`
  in the `A_Expr`, `BoolExpr` and `NullTest` arms, the first through `operator`), and
  those are exactly the variants `child` handles. The `FuncCall` arm is a leaf: it
  recurses into nothing, so no path ever steps through a function call, and `child` has
  nothing to do for one. The two share no name word (`child` and `router`), one is a
  free accessor returning `Option<&Node>`, the other a method returning
  `Result<Ex, Rejection>`; only the module pairs them. A checkable rule: when the lean
  side's variants are exactly those on which the rich side recurses (its arms that call
  the rich fn again, directly or through a callee such as `operator`), and the variant
  the lean side lacks is an arm that does not recurse, the lean side is the rich side's
  step function, not its twin; skip the pair, or at least do not gate.
- **Waived meanwhile:** `// unruster: ok(divergence/Node::FuncCall) 2026-12-11 — a path steps only where router recurses; a FuncCall ends it — unruster FIELD_REPORTS 2026-12-11 #95`, above `child`'s match (`crates/plan/src/merge/grouped.rs`).
- **Resolution (0.1.126):** the rule the report proposes, with one condition added. A pair is skipped when the rich side's match is in a fn that recurses: every variant the lean side handles is in an arm that reaches the rich fn again, and every variant it lacks is in an arm that does not. The arm may reach it directly or through fns of the same file (`router` → `operator` → `operand` → `router`). Only calls into the file's own code are followed: a free fn by its bare name or through `Self::`/`self::`/`super::`, and a method on `self`. Following any method name made `digits.parse()` reach `within` through a test helper named `parse`. The added condition: the lean side's catch-all must do nothing (`_ => None`, `_ => {}`, `false`, `Vec::new()`, `Ok(())`). Without it, a recursive `display` that recurses where `eval` does but prints the leaves it forgot by a catch-all would be skipped too, and that is a real miss. Across 15 repositories, pg_vitess's `child` pair goes, and so does its `defer_stores`/`assigns_result` pair, waived on 2026-12-07 for this reason, so that waiver lists as orphaned. Also gone are four advisory pairs of the same shape (`children`, the `cdecl` readers) scored 0.03–0.25. Nothing else moves. Test: `divergence_skips_the_step_function_of_a_recursive_walker`.

### 2026-12-11 #96 — divergence (`scope`): a relation between two variants (`stands_for(flying, wanted)`, whose explicit arms pair a force form with its gentle form and whose catch-all compares by equality) is paired with a `matches!` predicate of the same module, and gates at 0.48 for not naming a variant the predicate lists that has no force form — fleetpicket   [fixed in 0.1.126]

- **Version:** `unruster 0.1.125`
- **Command:** `unruster audit --gating-only`, from `~/projects/fleetpicket`
- **Row:** `divergence	HostAct	0.48	scope	RemoveReadOnly	crates::core::sentry::stands_for	crates/core/src/sentry.rs:200	crates::core::sentry::takes_down [5/18]	crates/core/src/sentry.rs:172`
- **Code:** `crates/core/src/sentry.rs`, in short:

  ```rust
  /// Whether a request takes something of a service down.
  fn takes_down(act: &HostAct) -> bool {
      matches!(act, HostAct::Stop(_) | HostAct::Kill(_) | HostAct::RemoveAddress(_)
          | HostAct::DropAddress(_) | HostAct::RemoveReadOnly(_))
  }

  /// Whether a request that is under way does what `wanted` asks, or more:
  /// the same request, or its form by force.
  fn stands_for(flying: &HostAct, wanted: &HostAct) -> bool {
      match (flying, wanted) {
          (HostAct::Kill(flying), HostAct::Stop(wanted))
          | (HostAct::DropAddress(flying), HostAct::RemoveAddress(wanted)) => flying == wanted,
          _ => flying == wanted,
      }
  }
  ```

- **Why it is wrong:** `stands_for` is a relation on two requests: its explicit arms
  are the pairs (force form, gentle form) of different variants, and its catch-all
  `_ => flying == wanted` is no rejection but the whole answer for every request that
  has no force form, `RemoveReadOnly` among them (the read-only address is under no
  watchdog, so its removal is asked again as it is; `insisting` returns it unchanged).
  The row appeared only when `RemoveReadOnly` joined `takes_down`: it says a variant
  is missing from a function whose catch-all handles it correctly. A checkable rule:
  a match on a tuple whose explicit arms each name two *different* variants is a
  relation between them, and a catch-all that compares the scrutinees for equality
  (or returns a value computed from both) handles the rest; such a function is not
  the lean side of a `scope` pair with a single-value predicate.
- **Waived meanwhile:** the line `--suggest-waivers` printed, above
  `crates/core/src/sentry.rs:200`.
- **Resolution (0.1.126):** the rule the report proposes. A lean side whose match is on a pair `(a, b)` is skipped when every explicit arm names two *different* variants, one per side (`(Kill(f), Stop(w))`, or an `|` of such pairs), and an unguarded catch-all reads both `a` and `b` (`_ => flying == wanted`). A tuple match whose catch-all does not read both (`_ => false`) is no relation and stays a pair. On fleetpicket the `stands_for` row is gone and nothing else moves. Test: `divergence_skips_a_relation_between_two_variants`.

### 2026-12-12 #97 — concepts (`signature`): inherent constructors returning `Self` on different types (`DkimKey::from_pem`, `Roots::from_pem`), plus `Roots`' own `with_pem` and `webpki_plus_pem`, gate at 0.76 as one concept declared four times — fleetcrypt   [fixed in 0.1.127]

- **Version:** `unruster 0.1.126`
- **Command:** `unruster audit --gating-only`, from `~/projects/fleetcrypt`
- **Row:** `concepts	signature	0.76	4	pem	(&str) -> Result<Self, KeyFormat>	src/dkim.rs:44	dkim::DkimKey::from_pem	duplicate	tls::Roots::from_pem src/tls.rs:82  tls::Roots::with_pem src/tls.rs:115  tls::Roots::webpki_plus_pem src/tls.rs:128`
- **Code:** fleetcrypt `src/dkim.rs:44` and `src/tls.rs:82-130`, reduced:
  ```rust
  pub mod dkim { pub struct DkimKey; impl DkimKey {
      pub fn from_pem(pem: &str) -> Result<Self, KeyFormat> { … } } }   // an RSA private key
  pub mod tls { pub struct Roots; impl Roots {
      pub fn from_pem(pem: &str) -> Result<Self, KeyFormat> { … }        // CA certificates only
      pub fn webpki_plus_pem(pem: &str) -> Result<Self, KeyFormat> { … } // Mozilla roots + CAs
      pub fn with_pem(self, pem: &str) -> Result<Self, KeyFormat> { … }  // adds CAs to self
  } }
  ```
- **Why it is wrong:** `Self` is a different type in each module, so the two `from_pem` share a
  name, not an interface: one parses a private key, the other CA certificates, and no trait or
  canonical home could serve both. Within `Roots` the three are three constructors of one type
  with different trust (bundle only, Mozilla plus, added to existing); `with_pem` also takes
  `self`, which the cluster drops. `from_<format>` on a type's inherent impl is Rust constructor
  vocabulary, as `from_str`/`from_bytes` are. The row became gating only when a second type
  gained `from_pem` (fleetcrypt v0.8.0); before that the same three `Roots` functions did not
  gate. Suggest: a `signature` cluster whose members return `Self` of different types is not one
  concept, and `self`-taking methods do not join receiver-less ones.
- **Waived meanwhile:** `// unruster: ok(concepts/signature:pem) 2026-12-12 — unruster FIELD_REPORTS 2026-12-12 #97` above `src/dkim.rs:44` in fleetcrypt.
- **Resolution (0.1.127):** the signature key now spells `Self` as the impl's own type (`tls::Roots`, `dkim::DkimKey`), so the two `from_pem` constructors fall into different clusters. Where the signature names `Self`, a method taking `self` keys apart from receiver-less fns, so `with_pem` leaves the cluster too. The receiver split is limited to `Self` signatures on purpose: applied to every signature, it shrank populations and moved unrelated clusters (in this repository, `(&str, &str) -> bool` went from 0.36 taxonomy to 0.61 duplicate). On fleetcrypt the #97 row goes, and so does a 0.66 `CmsSigner::from_pem` pairing of the same kind. `Roots::from_pem` / `webpki_plus_pem`, two constructors of one type, stay as an advisory 0.58 row. Elsewhere only KeyMoot moves: an advisory `() -> Self` row, 0.53 → 0.55. Test: `concepts_reads_self_as_the_impls_own_type`.

### 2026-12-12 #98 — error-swallows: a `.parse().ok()` on text taken from a method named `get` (a form's field) is rated `io` 0.55 and gates, though the dropped Result is the parse's — HuugeSched   [fixed in 0.1.127]

- **Version:** unruster 0.1.126
- **Command:** `unruster audit --gating-only`, from the repository root (`~/projects/HuugeSched`)
- **Row:** `error-swallows	.ok	0.55	io	setup::read_choices	src/setup/mod.rs:508` (and `:547`, the same shape)
- **Code:** reproduced in a crate of its own; only the receiver chain differs between the two functions:

  ```rust
  pub struct Form(Vec<(String, String)>);
  impl Form {
      pub fn get(&self, name: &str) -> &str {
          self.0.iter().find(|(n, _)| n == name).map_or("", |(_, v)| v.as_str())
      }
  }
  // .ok	0.55	io	— gates
  pub fn minutes_of(form: &Form) -> Result<i64, String> {
      let m: i64 = form.get("m").trim().parse().ok().filter(|m| *m > 0).ok_or("not minutes")?;
      Ok(m)
  }
  // .ok	0.25	decode	— advisory
  pub fn minutes_in(form: &Form) -> Result<i64, String> {
      let text = form.get("m");
      let m: i64 = text.trim().parse().ok().filter(|m| *m > 0).ok_or("not minutes")?;
      Ok(m)
  }
  ```

- **Why it is wrong:** the Result that `.ok()` drops is `str::parse`'s, a decode of text already in
  hand; `form.get` returns a `&str`, not a Result, and fetches nothing. The effect seems to be taken
  from a method named `get` anywhere in the receiver chain (a fetch, as `reqwest`'s), not from the
  call whose Result is discarded. Binding the field first (`minutes_in`) gives `decode` 0.25, so the
  same code gates or not with the line break. The failure is not swallowed either: `.ok_or(…)?`
  returns the setup page's error message.
- **Waived meanwhile:** the lines `--suggest-waivers` prints, above `src/setup/mod.rs:508` and `:547`,
  reason naming this report.
- **Resolution (0.1.127):** as the report reads it: the effect was taken from any IO verb in the chain, and `get` with an argument is not the zero-argument accessor that is exempt. The Result dropped is the outermost call's. When that call is a sync decode method (`parse`, `from_str`, `try_into`, …, nothing awaited), its receiver is the text it decodes, not a Result, so the effect is `decode` whatever came before. `minutes_of` now rates `decode` 0.25, like `minutes_in`. Test: `error_swallows_rates_a_parse_by_the_parse_not_its_receiver_chain`.

### 2026-12-12 #99 — error-swallows (`.unwrap_or_else`): a Result whose error was already turned into the function's failure one statement earlier (`r.as_ref().err().map(…)`) gates at 0.65 when the same Result is then unwrapped with a fallback — rdnf5   [fixed in 0.1.127]

- **Version:** `unruster 0.1.126`
- **Command:** `unruster audit --gating-only`, from `~/projects/rdnf5`
- **Row:** `error-swallows	.unwrap_or_else	0.65	unknown	crates::rdnf-repo::transfer::Client::with_bundle	crates/rdnf-repo/src/transfer.rs:294`
- **Code:** `crates/rdnf-repo/src/transfer.rs:280-294`, reduced:

  ```rust
  let roots = Roots::from_pem_file(bundle);
  let https_refused = unsupported.or_else(|| {
      roots.as_ref().err().map(|_| CurlError::new(77, format!("error setting certificate file: {}", bundle.display())))
  });
  // only so the client can be built for http; https is refused above
  let roots = roots.unwrap_or_else(|_| Roots::webpki());
  ```

- **Why it is wrong:** the error is not swallowed: the statement before reads the same `roots` by
  reference and turns its `Err` into `https_refused`, which every `https` transfer returns (curl's
  77, which librepo treats as fatal). The `unwrap_or_else` only supplies a value the refused path
  never uses. A Result inspected with `.as_ref().err()` / `.is_err()` / `if let Err` earlier in
  the same function, its error used, should not make a later fallback unwrap of it a swallow.
- **Waived meanwhile:** the line `--suggest-waivers` prints, above `crates/rdnf-repo/src/transfer.rs:294`, reason naming this report.
- **Resolution (0.1.127):** the rule proposed. Each fn body is scanned for the locals whose `Err` it looks at: `r.is_err()`, `r.as_ref().err()`, `r.as_ref().is_err()`, `if let Err(..) = &r` / `r.as_ref()`, `match &r { Err(..) => … }`. A later `.unwrap_or_else` / `.unwrap_or_default` / `.unwrap_or` of the same plain local is benign, family `inspected-before`. The same fallback with no earlier look still gates. A look on a closure's own parameter does not count, since two closures' `r` are two bindings: Sonzor's `.filter(|r| r.is_err())` followed by `.map(|r| r.unwrap_or_default())` stays a row. A closure reading an outer local does count; here `roots.as_ref().err()` is inside `or_else(|| …)`. Test: `error_swallows_spares_a_fallback_after_the_error_was_read`.

### 2026-12-12 #100 — error-swallows (`.map_err(|_|)`, `mutation`): a failed write mapped to the domain's own fixed failure and returned with `?`-able `Err` gates at 0.65, though nothing is swallowed and the reference (curl's write callback) reports the same fixed text — rdnf5   [fixed in 0.1.127]

- **Version:** `unruster 0.1.126`
- **Command:** `unruster audit --gating-only`, from `~/projects/rdnf5`
- **Row:** `error-swallows	.map_err(|_|)	0.65	mutation	crates::rdnf-repo::transfer::Xfer::write	crates/rdnf-repo/src/transfer.rs:637`
- **Code:** `crates/rdnf-repo/src/transfer.rs:634-638`:

  ```rust
  /// `lr_writecb`: everything written, or curl's write error.
  fn write(&mut self, bytes: &[u8]) -> Result<(), CurlError> {
      self.file
          .write_all(bytes)
          .map_err(|_| CurlError::new(code::WRITE_ERROR, "Failure writing output to destination"))
  }
  ```

- **Why it is wrong:** the failure propagates: the function returns it as curl's `CURLE_WRITE_ERROR`
  (23), which ends the transfer and which librepo treats as fatal. Only the io::Error's text is
  replaced, by the text dnf4 shows (curl's write callback returns a short count and never sees the
  errno, so `[Failure writing output to destination]` is what librepo prints). The same shape on
  reads in the same file (`.map_err(|_| open_failed())`) is not flagged; the `mutation` effect of
  `write_all` seems to be what lifts it to gating. A `map_err(|_| …)` whose closure builds the
  function's own error type, in a function returning that Result, is a conversion, not a swallow.
- **Waived meanwhile:** the line `--suggest-waivers` prints, above `crates/rdnf-repo/src/transfer.rs:637`, reason naming this report.
- **Resolution (0.1.127):** narrower than proposed. Excusing every `map_err(|_| …)` that builds the fn's own error type would hide the check's whole subject, the lost cause. What is wrong is the effect term: it weighs how badly a failure may go unnoticed, and a Result handed back to the caller is noticed. So a `.map_err(|_| …)` directly under `?`, `return`ed, or the fn's tail expression has its effect weighed at most as a decode. The row stays listed with its true effect (`mutation` 0.10) and cannot gate. Kept in a local instead of returned, it still gates at 0.65. Test: `error_swallows_does_not_gate_a_returned_map_err_on_a_write`.

### 2026-12-13 #101 — near-clones: two two-line constructors that each call the one shared helper with their own constants (`otl::feature_subtables(data, gpos, b"kern", PAIR, EXTENSION)` and `(…, gsub, b"ccmp", LIGATURE, EXTENSION)`) gate at 0.75 as clones — HuugeSched   [fixed in 0.1.127]

- **Version:** `unruster 0.1.126`
- **Command:** `unruster audit --gating-only`, from `~/projects/HuugeSched`
- **Row:** `near-clones	parse	0.75	2	2	25	b"kern"→b"ccmp", PAIR→LIGATURE	src/font/kern.rs:28	font::kern::Kerning::parse	src/font/liga.rs:21	font::liga::Ligatures::parse	free`
- **Code:** `src/font/kern.rs:28`, `src/font/liga.rs:21`:

  ```rust
  impl Kerning {
      pub(super) fn parse(data: &[u8], gpos: Range<usize>) -> Result<Self, FontError> {
          let lookups = otl::feature_subtables(data, gpos, b"kern", PAIR, EXTENSION)?;
          Ok(Self { lookups })
      }
  }
  impl Ligatures {
      pub(super) fn parse(data: &[u8], gsub: Range<usize>) -> Result<Self, FontError> {
          let lookups = otl::feature_subtables(data, gsub, b"ccmp", LIGATURE, EXTENSION)?;
          Ok(Self { lookups })
      }
  }
  ```

- **Why it is wrong:** the duplicated logic was already pulled out into `otl::feature_subtables`
  (the same change created it); what remains is each type's binding of that helper to its own
  table, feature tag and lookup type, then its own `Self`. There is nothing left to extract: a
  shared function would take the same constants and return a different type each time. Two
  bodies of one statement each that differ only in the arguments to one call, constructing
  different types, should not gate as clones (perhaps: a near-clone whose whole body is one call
  to a helper both share, plus `Ok(Self { … })`, is a wrapper, not a clone).
- **Waived meanwhile:** `// unruster: ok(near-clones/parse) 2026-12-13 — …` above `src/font/kern.rs:28`.
- **Resolution (0.1.127):** two bodies under the short-body size (40 tokens), each building `Self` in impls of different types, are now ranked down by 0.20, like self-named, SQL-only and subject-only pairs: 0.75 → 0.55, listed, not gating. Their differing leaves are each type's own constants, and a function over both would still return a different type each time. A drifted constant between them stays readable. Test: `near_clones_ranks_down_constructors_of_different_types`.

### 2026-12-15 #102 — missing capability: no check that a repository's locked crate versions are the fleet's chosen ones — FleetCptn (every Rust repository)   [fixed in 0.1.128]

- **Version:** `unruster 0.1.127`
- **Command:** `unruster audit --gating-only`, from each Rust repository's root (its gate step)
- **Row:** none: nothing compares a repository's `Cargo.lock` with a version the fleet has chosen,
  so every repository drifts on its own and the gate is silent.
- **Code:** the fleet's ten Rust offerings and its tools, `~/projects/*/Cargo.lock`. Measured
  2026-11/12 by the FleetCptn session:
  - 4209 crate builds across ten offerings for 1204 distinct crate versions;
  - tokio locked at 4 versions across the fleet, rustls at 4, hyper at 3, reqwest 0.12 and 0.13
    both inside KeyMoot (66 crate names locked twice in KeyMoot alone: old and new RustCrypto,
    ring beside aws-lc-rs); fleetcrypt pinned at six tags (`v0.3.0` to `v0.9.1`), KeyMoot's SDK
    four ways;
  - 2026-12-15, with sccache: Sonzor's release build after Canary's reused 13 of its 270 Rust
    crates from Canary's (4.8 %), while Canary built again reused 85 % (88 s → 28 s). The crates
    are the same; their locked versions and features are not.
- **Why it is wrong:** the operator wants one version per crate across the fleet (2026-12-15), so a
  crate compiles once on the Mac for every offering (sccache, a shared build cache) and an upgrade
  happens once, deliberately. Without a gate, consolidation decays the day after it lands.
- **Wanted** (the operator's request; the design is unruster's):
  1. **A master version list**, kept in FleetCptn (proposed: `fleet/standard/crates.kdl`, its
     format unruster's to define): per crate the fleet's version (exact, as locked), for registry
     and git crates alike (a git crate by its tag or rev, as fleetcrypt), optionally the features
     that make one build of it.
  2. **A gating check** (say `crate-versions`) that reads every `Cargo.lock` of the repository and
     gates a crate the list names but which is locked at another version, and a crate locked twice
     at different versions (unless the list allows the pair, as an upstream that forces it).
     A direct dependency the list does not name is advisory at first (a new crate is a list
     change in FleetCptn, not a repository's choice).
  3. **Finding the list:** a key in the repository's unruster config naming its path (FleetCptn's
     own repository and the offerings at `../FleetCptn/fleet/standard/…`), a clear row when the
     key is missing or the file is unreadable, never a silent pass.
  4. `--suggest-waivers` for a crate an offering cannot move yet, its reason naming why;
     `explain crate-versions` with the repair recipe (`cargo update -p <crate> --precise <v>`,
     or the `Cargo.toml` requirement to raise).
  5. Fast enough for the gate: lock files only, no network, no `cargo metadata` call needed.
- **Rollout, for the release note:** once it gates, every repository fails until it is aligned.
  The FleetCptn session writes the list (newest versions across the fleet) and sends each
  offering its report in the same step, so the gate and the alignment land together.
- **Waived meanwhile:** nothing (a missing capability carries nothing).
- **Resolution (0.1.128):** new check `crate-versions`, in `audit` and as `unruster crate-versions`. It reads every `Cargo.lock` under the root (not `target/`, `vendor/`, or test fixtures), with no network and no `cargo metadata`. The list is named by `crates "<path>"` in the repository's new `unruster.kdl`, relative to that file. The list is KDL, one node per crate: `crate "tokio" "1.48.0"`, `crate "fleetcrypt" tag="v0.9.1"` (or `rev="<sha prefix>"`), with optional children `also "<version|tag>" reason="…"` (a second version allowed) and `features "a" "b"`. These rows gate:
  - `off-list`: a listed crate locked at another version, one row per lock file and version, its `fix` column giving `cargo update -p <crate>@<locked> --precise <v>` or the tag to set;
  - `twice`: an unlisted crate locked at two or more versions in the repository;
  - `config`: no `unruster.kdl`, no `crates` key, an unknown setting, or a list that does not read (never a silent pass);
  - `list`: a broken list entry, at the list's own line;
  - `lock`: a lock file that does not parse.

  These rows are advisory:
  - `unlisted`: a direct dependency the list does not name;
  - `feature`: a `Cargo.toml` asking a listed crate for a feature its `features` do not name.

  A repository with no `Cargo.lock` gets no rows. Waivers live in `unruster.kdl`, since `Cargo.lock` keeps no comments. One line there covers the whole repository for its key (`crate-versions/tokio@1.47.1`, `…/hyper@0.14.32+1.7.0`, `…/config`). `--suggest-waivers` prints it, and `waivers --orphaned` lists it once the lock moves. `explain crate-versions` gives the format and the repair recipe. This repository carries its own `unruster.kdl`, with a `config` waiver until FleetCptn writes the list. Tests: `crate_versions_*` in `tests/cli.rs`.
- **Extended (0.1.129), at the operator's request:** `unruster crate <name> [--need <v>]` answers before a crate is added:
  - for a listed crate, the fleet's version and the newest published one;
  - with `--need`, the upgrade path across the repositories on the list;
  - for an unlisted crate, listed alternatives, its transitive builds in the fleet, and the line that registers it.

  `gate --hook` asks it for each crate a `Cargo.toml` edit adds. `unlisted` now gates: the list should name every direct dependency in the fleet. Tests: `crate_*` and `gate_hook_stops_a_manifest_edit_that_adds_an_unlisted_crate`.

### 2026-12-16 #103 — crate-versions (`off-list`): the fix column names the list's main version when the locked one sits on the line of an `also`, so it sends you to an update cargo cannot make — KeyMoot   [fixed in 0.1.130]

- **Version:** unruster 0.1.129
- **Command:** `unruster crate-versions` (and `unruster audit --gating-only`), from KeyMoot's root, `unruster.kdl` naming `../FleetCptn/fleet/standard/crates.kdl`
- **Row:** `off-list	crypto-common	0.1.6	0.2.2	cd Server && cargo update -p crypto-common@0.1.6 --precise 0.2.2 (raise the Cargo.toml requirement if it refuses)	Server/Cargo.lock:821`
- **Code:** the list has
  ```kdl
  crate "crypto-common" "0.2.2" {
      also "0.1.7" reason="held by cipher, digest"
  }
  ```
  and KeyMoot's `Server/Cargo.lock` locks `crypto-common 0.1.6` through `digest 0.10.7` ← `sha2 0.10.9` ← `wasm_split_macros 0.2.2` ← leptos 0.8.23, beside `crypto-common 0.2.2`.
- **Why it is wrong:** 0.1.6 is off-list, rightly, but the allowed version on its line is the `also` 0.1.7, not 0.2.2. `cargo update -p crypto-common@0.1.6 --precise 0.2.2` cannot be done (digest 0.10 requires `^0.1`), and "raise the Cargo.toml requirement" points at a requirement the repository does not have: a third-party crate holds the line. I read the row as "needs an `also` in the fleet list" and nearly asked FleetCptn for one that already exists. `cargo update -p crypto-common@0.1.6 --precise 0.1.7` closes it (it also moves generic-array 0.14.9 to 0.14.7, which crypto-common 0.1.7 pins). Expected: when the locked version shares a semver line with an `also`, the target column and the fix name that `also` version.
- **Waived meanwhile:** nothing; the lock moved to 0.1.7.
- **Resolution (0.1.130):** the target of an `off-list` row is the list's version, or the `also` on the locked version's semver line (caret rule). That row shows `0.1.7 (the \`also\` on this line)` and the fix `cargo update -p crypto-common@0.1.6 --precise 0.1.7`. A `--precise` is never printed across a semver line any more:
  - a direct dependency on another line is told to raise its `Cargo.toml` requirement (and adapt the code);
  - a line a third-party crate holds gets `cargo tree -i <crate>@<locked>` and "moves with that dependency, or the list names this line with an \`also\`".

  Tests: `crate_versions_sends_a_lock_on_an_also_line_to_the_also`, `crate_versions_never_prints_a_precise_across_a_semver_line`.

### 2026-12-16 #104 — missing capability: no check that a repository builds with the fleet's Rust toolchain — FleetCptn (every Rust repository)   [fixed in 0.1.130]

- **Version:** `unruster 0.1.129`
- **Command:** `unruster audit --gating-only`, from each Rust repository's root (its gate step)
- **Row:** none: nothing compares a repository's `rust-toolchain.toml` with the toolchain the fleet
  has chosen, so a repository with no pin silently builds with whatever `stable` rustup has.
- **Code:** the fleet's 43 Rust repositories, 2026-12-16 (FleetCptn session):
  - 19 pin `channel = "1.97.1"` (KeyMoot, Sonzor, Weyzzer, … mostly in `Server/rust-toolchain.toml`);
  - 22 pin nothing (Canary, FleetCptn, KnowBr, dbmule, fleetcrypt, rdnf5, typescripter, unruster
    itself, …), so they follow `stable`;
  - `MathePals/firmware/rust-toolchain.toml` says `channel = "stable"`;
  - `MotorSpass/Firmware/main/rust-toolchain.toml` says `channel = "esp"` (Espressif's Xtensa fork,
    a real exception).
- **Why it is wrong:** the operator wants one toolchain across the fleet (2026-12-16). rustc's
  version is part of every sccache key and of cargo's fingerprints, so the day `rustup update`
  moves `stable` to 1.98 the unpinned repositories stop sharing compiled crates with the pinned
  ones, the same split #102 removed for crate versions. Measured: today `stable` and `1.97.1` are
  the same compiler and do share (a crate built with `+stable` is an sccache hit under `+1.97.1`).
- **Wanted** (the design is unruster's):
  1. **The fleet's toolchain in the crate list** (say `toolchain "1.97.1"` in
     `fleet/standard/crates.kdl`); until then FleetCptn records it in
     `fleet/standard/rust-toolchain.toml`.
  2. **A gating row** (in `crate-versions`, or its own check) when a directory holding a
     `Cargo.lock` builds with another toolchain: no `rust-toolchain[.toml]` governing it (the
     nearest one upward, as rustup resolves it), or a `channel` other than the fleet's.
     `components` and `targets` are the repository's own and never compared.
  3. **A waiver with a reason** for a real exception (`channel = "esp"` in MotorSpass's Xtensa
     firmware), via `--suggest-waivers`.
  4. `explain` with the repair: the `rust-toolchain.toml` to add, copied from the fleet's.
- **Waived meanwhile:** nothing (a missing capability carries nothing).
- **Resolution (0.1.130):** the list takes one `toolchain "1.97.1"` node. With it, `crate-versions` gives each lock file's directory a gating `toolchain` row in two cases:
  - no `rust-toolchain[.toml]` governs it (rustup's nearest one upward, `rust-toolchain` before `.toml`): the fix is the `rust-toolchain.toml` to add, `[toolchain] channel = "1.97.1"`;
  - the governing file names another channel: the row sits at that file's `channel` line.

  `components` and `targets` are never compared. The waiver key is `toolchain@<the lock's directory>` (`toolchain@.` at the root, `toolchain@Firmware/main` for MotorSpass's `esp`), printed by `--suggest-waivers`. `explain crate-versions` gives the repair. A list without `toolchain` checks nothing, so the rollout starts when FleetCptn adds the line. Test: `crate_versions_holds_each_lock_to_the_fleets_toolchain`.

### 2026-12-16 #105 — crate-versions (`feature`): a feature that a listed feature already turns on (tokio `rt` under `full`) is a row, and the fix says "drop the feature" — FleetCptn (fleetcrypt, rdnf5, pg_vitess, HuugeSched, …)   [fixed in 0.1.130]

- **Version:** `unruster 0.1.129`
- **Command:** `unruster crate-versions --top 0`, from `~/projects/fleetcrypt`, with
  `crate "tokio" "1.54.2" { features "full" }` in `FleetCptn/fleet/standard/crates.kdl`
- **Row:** `feature	tokio	feature rt	features full	drop the feature, or add it to `tokio`'s features in ../FleetCptn/fleet/standard/crates.kdl	Cargo.toml:79`
  (and `macros`, `net`, `io-util`; 76 such rows across 14 repositories)
- **Code:** `tokio = { version = "1", features = ["rt", "macros", "net", "io-util"] }` (fleetcrypt
  `Cargo.toml:79`): a library asking for the few tokio features it uses, which is right for a
  library.
- **Why it is wrong:** `full` turns on `rt`, `macros`, `net`, `io-util` (tokio's own `[features]`,
  in `~/.cargo/registry/src/…/tokio-1.54.2/Cargo.toml`), so a dependent asking for `full` builds
  exactly the list's tokio: nothing is outside "the one build". The row compares names, and its fix
  ("drop the feature") would break the library. Expected: expand the list's `features` through the
  crate's own `[features]` table (read from the registry source cache, no network) and row only a
  feature outside that closure.
- **Also, a miss for the same goal:** the check cannot see an application asking for *fewer*
  features than the list (`tokio = { features = ["rt", "macros"] }` in a binary), which builds a
  different tokio and shares nothing in sccache. Perhaps an advisory row when a repository with a
  binary target resolves a listed crate to fewer than the list's closure (cargo's resolved
  features are not in Cargo.lock, so this may need the union of the repository's own requests).
- **Waived meanwhile:** nothing; FleetCptn names `full`'s parts in the list instead
  (`features "full" "fs" "io-std" … "time" "test-util"`), which silences the false rows.
- **Resolution (0.1.130):** the list's `features` are expanded through the crate's own `[features]` before comparing, read from cargo's unpacked registry sources at the list's version (else a version the repository locks), no network. The expansion includes `default`, and treats `dep:x` and `x/feature` as turning on the optional dependency `x`. Only a feature outside that closure is a row: `rt`, `macros` and `net` under `full` are not.

  Without the crate's sources the names are compared as before, and the row says so (`cargo fetch` lets the check expand them).

  Not done: the other direction, an application asking for fewer features than the list's closure. Cargo's resolved features are not in `Cargo.lock`, and the union of a repository's own requests is not what cargo builds once dependencies add theirs. It stays open as a separate gap if it is wanted.

  Test: `crate_versions_expands_the_lists_features_through_the_crates_own`.

### 2026-12-16 #106 — crate-versions (`off-list`): for a family cargo locks in step (wasm-bindgen, js-sys, web-sys, wasm-bindgen-futures), each row's one-crate `cargo update --precise` fails, and no row says to move the family together — Prusselise   [fixed in 0.1.130]

- **Version:** `unruster 0.1.129`
- **Command:** `unruster crate-versions`, from `~/projects/Prusselise`, `unruster.kdl` naming `../FleetCptn/fleet/standard/crates.kdl` (FleetCptn 41387ff)
- **Row:** `1.00	off-list	wasm-bindgen	0.2.127	0.2.130	cargo update -p wasm-bindgen@0.2.127 --precise 0.2.130 (raise the Cargo.toml requirement if it refuses)	Cargo.lock:1362` (and the same shape for `js-sys 0.3.104→0.3.107`, `web-sys 0.3.104→0.3.107`, `wasm-bindgen-futures 0.4.77→0.4.80`)
- **Code:** `Cargo.lock` of Prusselise before the fix; the family comes in through `reqwest 0.12` (wasm-only deps, still locked). `js-sys 0.3.104` requires `wasm-bindgen = "=0.2.127"`, and `wasm-bindgen-futures`/`web-sys` require `js-sys = "=0.3.104"`, so every one of the four printed commands fails, e.g. `error: failed to select a version for the requirement wasm-bindgen = "=0.2.127" … required by package js-sys v0.3.104`.
- **Why it is wrong:** the fix column is the repair the reader runs, and here none of the four works on its own; the fallback hint ("raise the Cargo.toml requirement") is wrong too, since none of them is a direct dependency. What works is one update naming the whole family, including the unlisted members that also move (`wasm-bindgen-macro`, `-macro-support`, `-shared`): `cargo update -p wasm-bindgen -p js-sys -p web-sys -p wasm-bindgen-futures -p wasm-bindgen-macro -p wasm-bindgen-macro-support -p wasm-bindgen-shared`, which landed exactly on the list's versions. Perhaps: when off-list rows share an `=` requirement between them in `Cargo.lock`'s dependency edges (or a known family), print one grouped command instead of one per row; or at least say in `explain crate-versions` that `=`-pinned families move together.
- **Waived meanwhile:** nothing; the grouped update fixed the rows.
- **Resolution (0.1.130):** off-list locks tied by an `=` requirement are grouped per lock file, from cargo's index cache (no network). Two ties count:
  - the target version pins a dependency the lock holds at another version (`serde 1.0.230` → `serde_core =1.0.230`);
  - a locked dependent pins the version being left (`js-sys 0.3.104` → `wasm-bindgen =0.2.127`).

  Both are followed transitively, and unlisted members are included (`wasm-bindgen-macro`). Each row of a family of two or more prints the one command, `cargo update -p js-sys@0.3.104 -p wasm-bindgen-macro@0.2.127 -p wasm-bindgen@0.2.127`, with the versions it should land on. Grouped `-p` takes each member to its newest compatible release, so the row says to run crate-versions again. A crate whose versions the index cache does not hold keeps its single-row fix. Test: `crate_versions_moves_an_exactly_pinned_family_in_one_command`.

### 2026-12-16 #107 — error-swallows (`.ok`, `let-else-ok`, `match-err-wild`): a lookup in an in-memory lopdf `Dictionary` (`dict.get(b"Key")`) is classified `io` and gates at 0.55 — md2pdf   [fixed in 0.1.130]

- **Version:** unruster 0.1.129
- **Command:** `unruster audit --gating-only`, from `~/projects/md2pdf`
- **Row:** `error-swallows	.ok	0.55	io	render::subset::subset_one	src/render/subset.rs:141` (and the same at `:142`, `:156`, `let-else-ok … :171`, `render::vector::register … src/render/vector.rs:212`; already at HEAD: `match-err-wild	0.65	io	render::vector::import`, `.ok	0.55	io	render::internal::add_outline`)
- **Code:**
  ```rust
  let type0 = doc.get_dictionary(type0_id)?;            // lopdf::Document, parsed, in memory
  let is_type0 = type0.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Type0");
  // …
  let Ok(font_file_id) = descriptor.get(b"FontFile2").and_then(Object::as_reference) else {
      return Ok(()); // not embedded: nothing to shrink
  };
  ```
- **Why it is wrong:** `lopdf::Dictionary::get` is a lookup in a map already in memory; its `Err` means "no such key" (or `ObjectType`, "not a name"), which in a PDF dictionary is an ordinary answer: an optional key that is absent. Nothing did I/O and nothing outside the process moved. The `io` class seems to come from the method name `get`, as in #40 (a `HashMap::get`) and #46 (a local closure named `get`). Note the same function also holds `.ok` rows scored `0.20 unknown` (`subset.rs:162`, `descendant.get(…).and_then(|d| doc.dereference(d))`), so the class flips with the chain's shape, not with what it does. Expected: a `get` on a value whose type is a map-like dictionary of an external crate (lopdf `Dictionary`, or any receiver not reached through a client, pool, socket or path) is `decode`, not `io`.
- **Waived meanwhile:** the five rows in code this change wrote (`src/render/subset.rs:141`, `:142`, `:156`, `:171`; `src/render/vector.rs:212`), each `// unruster: ok(error-swallows/…) 2026-12-16 — absent PDF key is a valid answer, in-memory lookup — unruster FIELD_REPORTS 2026-12-16 #107`. The two rows already at HEAD (`vector::import`, `internal::add_outline`) are the same case and were left for md2pdf's own follow-up.
- **Resolution (0.1.130):** a method-call `get` family verb with arguments (`dict.get(b"Key")`, `doc.get_object(id)`) is no longer I/O on its own. Like a zero-argument accessor, it counts as I/O only when awaited or on a receiver that leaves the process (`client.get(url)`). A path call that names the request (`ureq::get(url)`) is still I/O. All seven md2pdf rows drop below the gate; their waivers turn orphaned. Test: `a_keyed_get_is_a_lookup_unless_it_leaves_the_process` (unit, error_swallows).

Also seen for #106 (families locked in step), md2pdf 2026-12-16: `cargo update -p serde@1.0.185 --precise 1.0.230` (the row's fix) fails with `failed to select a version for serde_core` because `serde_core`/`serde_derive` are locked at 1.0.229; `cargo update -p serde -p serde_core -p serde_derive -p serde_json` moved all four to the listed versions at once.

### 2026-12-16 #108 — crate-versions (`off-list`, git): when the older tag comes from a path dependency's own workspace, the fix says to set the tag the repository's Cargo.toml already has — TorqStead   [fixed in 0.1.131]

- **Version:** unruster 0.1.130
- **Command:** `unruster crate-versions` (and `unruster audit --gating-only`), from `~/projects/TorqStead`, `unruster.kdl` naming `../FleetCptn/fleet/standard/crates.kdl` (FleetCptn 41387ff)
- **Row:** `crate-versions	1.00	off-list	fleetcrypt	git tag v0.4.1	git tag v0.9.1	set \`tag = "v0.9.1"\` on \`fleetcrypt\` in Cargo.toml, then cd Server && cargo update -p fleetcrypt	Server/Cargo.lock:1203`
- **Code:** `Server/Cargo.toml` already reads `fleetcrypt = { git = "…/fleetcrypt.git", tag = "v0.9.1" }`, and `Server/Cargo.lock` holds both `fleetcrypt 0.9.1 (tag=v0.9.1)` and `fleetcrypt 0.4.1 (tag=v0.4.1)`. The v0.4.1 one is reached through StoreBis's crates, taken by path (`storebis-client`, `storebis-grant`, `storebis-seal` in `../StoreBis/Server/Toolbox/`), whose `fleetcrypt.workspace = true` resolves in StoreBis's own workspace manifest (`../StoreBis/Server/Cargo.toml`: `tag = "v0.4.1"`). `cargo tree -i fleetcrypt@0.4.1` shows it.
- **Why it is wrong:** the row is right (two tags locked) but its repair is one the reader has already done, and `cargo update -p fleetcrypt` is ambiguous with two locked. Nothing in this repository can move it: the tag is set in the other repository's workspace. The lock entry carries no source path, but the dependents in `Cargo.lock` (`storebis-client`, … with no `source`, i.e. path packages) do, and a path package outside the root is a different workspace. Expected: when every dependent of the off-list git package is a path package outside the repository root, the fix names that holder ("held by storebis-client, storebis-grant, storebis-seal, path dependencies from ../StoreBis: move the tag there"), as the `twice` rows already point to `cargo tree -i`. The same holds for a registry crate pinned by a path dependency's manifest.
- **Waived meanwhile:** nothing; the row stays open until StoreBis moves to v0.9.1.
- **Resolution (0.1.131):** a path dependency the manifests take from outside the root marks that package, and the path packages only it brings in, as another repository's. When every package depending on an off-list lock is one of those, the fix names them and the workspace manifest the repository's own path dependencies among them belong to (the nearest `Cargo.toml` with `[workspace]` upward), for a tag, a rev, a git source or a registry requirement on another semver line: TorqStead's row now reads `held by storebis-client, storebis-grant, storebis-seal, path packages of another repository: the tag is set in ../StoreBis/Server/Cargo.toml; set \`tag = "v0.9.1"\` there, and this lock follows on its next cargo build`. Their dependencies no longer count as the repository's own (no `unlisted` row, no "raise it in Cargo.toml"). Where the repository's own fix stays, a lock holding two versions updates with `-p fleetcrypt@0.4.1`. The row itself still gates, as reported: the waiver names StoreBis. Test: `crate_versions_names_the_outside_workspace_that_holds_an_old_tag`.

### 2026-12-16 #109 — field-uses / fields: a read through a binding from an enum variant's tuple pattern (`Occ::Surface(s) => s.role`) is not counted, and the note says the field is never read — Augrym   [fixed in 0.1.132]

- **Version:** unruster 0.1.131
- **Command:** `unruster field-uses Surface role` (and `unruster fields Surface`), from `~/projects/Augrym/Toolbelt/plat`
- **Row:**
  ```
  (0 reads, 0 writes, 5 inits; via: 0 type-inferred, 0 unknown receiver; strict=true)
  note: no site reads `Surface::role` — 5 init(s) and no read, so the value is written and never used. Confirm with `--scope all` before removing it: a field read only from tests looks exactly like this one.
  ```
  `fields Surface` says the same of all eight fields: `note: written and never read: material, shape, decal, slant, role, flow, pattern, author`.
- **Code:** the smallest repro, a crate of its own:
  ```rust
  pub struct Surface {
      pub role: u8,
  }

  pub enum Occ {
      Surface(Surface),
      Empty,
  }

  pub fn role_of(o: &Occ) -> u8 {
      match o {
          Occ::Surface(s) => s.role,
          Occ::Empty => 0,
      }
  }

  pub fn make() -> Occ {
      Occ::Surface(Surface { role: 1 })
  }
  ```
  `unruster field-uses Surface role` gives `(0 reads, 0 writes, 1 inits …)` and the never-read note. In Augrym, `Toolbelt/plat/src/expand.rs` `merge` and `merge_group` read `s.role`, `s.material`, `s.decal` and the rest through `Occ::Surface(s)` (also `if let Occ::Surface(s) = o`, and `match o { Occ::Surface(s) if s.decal.is_none() … }`).
- **Why it is wrong:** a miss that misleads. `s` is bound by a tuple-variant pattern whose payload type is plain from the enum's declaration, so every `s.<field>` is a read of `Surface`. The run counts none, still reports `0 unknown receiver` and `strict=true`, and its note invites removing fields the code reads in many places. Expected: infer a pattern binding's type from the variant's field type (match arms, `if let`, `let … else`, guards), or at least count these as unknown receivers, not as no reads.
- **Waived meanwhile:** nothing (an advisory note, not a gating row)
- **Resolution (0.1.132):** the index behind the local inference now holds each tuple struct's and enum variant's payload types (through `Box`/`Rc`/`Arc`) and each struct variant's fields, and a pattern's bindings take their type from it: match arms (guards included), `if let` and `while let` (each `let` of a `&&` chain), `let … else` and destructuring `let`, `Self::Variant` in an impl, a bare variant name when one enum has it. The arm's and the `if let`'s bindings hold only inside them. In Augrym's plat, `field-uses Surface role` now counts 15 reads and `fields Surface` reads seven of the eight fields. The eighth, `author`, is read only as `.filter(|f| f.author.is_some())`, a closure's parameter over a chain, which the inference does not type: rather than "never read", the note now says that N reads of `.author` are on receivers of unknown type and points to `--candidates` (`fields` lists it as `author (6)`), which is the report's second ask. Test: `a_read_through_a_variant_patterns_binding_is_a_read`.

### 2026-12-16 #110 — every command: outside a git repository `.gitignore` is not read, though the help says "respects .gitignore", so `target/` is scanned — FleetCptn (fltmgr's release builds of every Rust offering)   [fixed in 0.1.133]

- **Version:** unruster 0.1.131
- **Command:** `unruster audit --gating-only`, run by an offering's `buildtools/release.sh` in the export fltmgr's `release` builds from (`$TMPDIR/fltmgr-build/<offering>/<release>/`: `git archive` of the commit, no `.git`, by design since fltmgr V213); and `unruster inventory` in the scratch crate below
- **Row:** none wrong, a slow run: Augrym's audit took about 13 minutes in the export and well under one in its checkout (fltmgr FINDINGS V289, "Also seen"). In the export, `target/` holds the build cache fltmgr links in (`target/x86_64-unknown-linux-musl`, `target/release`: build scripts' generated `.rs` under `build/*/out/`) and the dbmule clone the release script builds (`target/dbmule`, a whole Rust workspace).
- **Code:** a crate with `.gitignore` = `target/`, `src/lib.rs` = `pub fn kept() {}` and `target/junk/src/lib.rs` = `pub fn ignored_by_gitignore() {}`, no `.git`:
  ```
  $ unruster inventory | grep -E 'kept|ignored_by'
  fn	pub	1	kept	src/lib.rs:1
  fn	pub	1	target::junk::ignored_by_gitignore	target/junk/src/lib.rs:1
  $ git init -q . && unruster inventory | grep -E 'kept|ignored_by'
  fn	pub	1	kept	src/lib.rs:1
  ```
- **Why it is wrong:** `--root`'s help says "respects .gitignore" without a condition, and `--exclude` "Applied on top of .gitignore". The `ignore` crate reads `.gitignore` only inside a git repository unless `WalkBuilder::require_git(false)` is set, so a tree exported from git (a release build, a `git archive`, a tarball) is scanned whole, `target/` included: slow, and its findings can include code that is not the repository's. Expected: read `.gitignore` files whether or not a `.git` is present (`require_git(false)`), or say in the run's notes that they were not read and why. typescripter may share it (not checked).
- **Waived meanwhile:** nothing; fltmgr keeps its export without `.git` (V213) and does not work around it
- **Resolution (0.1.133):** every walk reads `.gitignore` with or without a `.git` (`WalkBuilder::require_git(false)`): the scan every command shares, the parse cross-check's own walk, and `unruster crate`'s lock-file walk. The scratch crate's `target/junk` is no longer scanned. Inside a git repository nothing changes. Test: `gitignore_is_read_without_a_git_directory`. typescripter was not checked: it lives in its own repository.

### 2026-12-17 #111 — near-clones: two repository functions of different tables, whose only shared part is sqlx's bind-and-execute shape, are reported as clones — Atlaniq   [fixed in 0.1.134]

- **Version:** unruster 0.1.133
- **Command:** `unruster audit --gating-only`, from `~/projects/Atlaniq`
- **Row:** `near-clones	update	0.75	1	2	47	"UPDATE list SET name = coalesce($3, name), threshold = coalesce($4, threshold) …"→"UPDATE note SET body = $3, body_text = $4, updated_at = now() …"	Rigging/aq-db/src/lists.rs:169	Rigging::aq-db::lists::update	Rigging/aq-db/src/notes.rs:126	Rigging::aq-db::notes::update	free`
  and `near-clones	delete	0.75	1	2	39	"UPDATE list SET deleted_at = now() …"→"UPDATE note SET deleted_at = now() …"	Rigging/aq-db/src/lists.rs:191	Rigging::aq-db::lists::delete	Rigging/aq-db/src/notes.rs:146	Rigging::aq-db::notes::delete	free`
- **Code:** `Server/Rigging/aq-db/src/lists.rs` `update`/`delete` and
  `Server/Rigging/aq-db/src/notes.rs` `update`/`delete`: each is
  `sqlx::query("<one statement>").bind(scope.workspace_id()).bind(id)….execute(db).await?; Ok(done.rows_affected() == 1)`.
  `update` sets different columns of different tables (a list's name and
  threshold; a note's body, its text and `updated_at`); `delete` soft-deletes
  a row of `list` or of `note`.
- **Why it is wrong:** the only difference that matters is the SQL literal,
  and it is the whole function. The repository's rule (sqlx forbids SQL built
  at run time) keeps the table and columns from being a parameter, so there
  is no shared helper to extract: the "fix" would be a macro that writes the
  statement, which reads worse than two four-line functions. Repository
  functions whose bodies are the sqlx call chain around different static
  SQL could be compared on the SQL (different table → not a clone), or the
  bind/execute boilerplate discounted.
- **Waived meanwhile:** the two lines `--suggest-waivers` printed, above
  `Server/Rigging/aq-db/src/lists.rs` `update` and `delete`, reason
  `unruster FIELD_REPORTS 2026-12-17 #111`.
- **Again, 2026-12-17:** `near-clones	delete	0.75	1	3	39	"UPDATE note SET deleted_at = now() …"→"UPDATE saved_search SET deleted_at = now() …"	Server/Rigging/aq-db/src/notes.rs:146	notes::delete	Server/Rigging/aq-db/src/saved_searches.rs:216	saved_searches::delete`:
  every new table with a soft delete adds a member to the cluster (three
  now), and each needs its own waiver. Waived above `notes.rs` `delete`
  with the line `--suggest-waivers` printed, same reason.
- **Resolution (0.1.134):** a differing leaf that is two static SQL
  statements is compared on the tables each names (the word after `FROM`,
  `INTO`, `UPDATE`, `JOIN`, `TABLE`, keywords skipped): different tables make
  the two bodies different operations, so they are no pair and no edge of a
  family, whatever else differs beside the statement. Two statements on one
  table stay listed, ranked down as since #22. On Atlaniq the near-clones
  list goes from 31 pairs to 22, none gating, and the three waivers naming
  this report show in `waivers --orphaned`. Tests:
  `near_clones_compares_static_sql_on_its_tables`,
  `statements_on_different_tables_are_not_a_pair`.

### 2026-12-17 #112 — concepts (`signature`): zero-argument functions that each return a different value of one configuration type (presets that `json!` cannot make `const`) are reported as one interface declared three times — Atlaniq   [fixed in 0.1.134]

- **Version:** unruster 0.1.133
- **Command:** `unruster audit --gating-only`, from `~/projects/Atlaniq`
- **Row:** `concepts	signature	0.70	3	ask	() -> Ask	Server/Rigging/aq-claude/src/lookup.rs:125	Server::Rigging::aq-claude::lookup::us_entity_ask	duplicate	Server::Rigging::aq-claude::lookup::website_ask Server/Rigging/aq-claude/src/lookup.rs:289  Server::Rigging::aq-claude::people::ask Server/Rigging/aq-claude/src/people.rs:103`
- **Code:** `pub struct Ask { pub system: &'static str, pub tools: Value, pub schema: Value }`
  and one builder `pub fn request(model, company, effort, max_tokens, ask: &Ask) -> Value`.
  Each web lookup's question is a function returning its `Ask`:
  `lookup::us_entity_ask()`, `lookup::website_ask()`, `people::ask()`, each a
  different prompt, tool set and JSON schema, written with `serde_json::json!`
  (so they cannot be `const`).
- **How it came about:** the previous shape, three
  `body(model, &Company, effort, max_tokens) -> Value` functions that each
  built the whole request, was rightly reported (a real duplicate, the request
  envelope written three times). Factoring the envelope into `request` and
  keeping only each question's data moved the row onto the data functions.
- **Why it is wrong:** there is no interface here to drift: each function is a
  named value, as three `const`s of one type would be, and `concepts` does not
  report three `const X: Ask`. Collapsing them (an enum and a `match`) would
  only move the three values under one name, and would tie `lookup.rs` and
  `people.rs` together for no gain. A zero-argument function whose body is a
  struct literal (or a `json!`) could be treated as a constant: no cluster.
- **Waived meanwhile:** the line `--suggest-waivers` printed, above
  `Server/Rigging/aq-claude/src/lookup.rs` `us_entity_ask`, reason
  `unruster FIELD_REPORTS 2026-12-17 #112`.
- **Later the same day (0.1.133):** two more presets of the same kind,
  `parent::ask()` and `enrich::ask()` (Atlaniq's parent and enrichment
  lookups), made the row move rather than grow: `us_entity_ask` left the
  cluster, the waiver above it suppressed nothing (`waivers --orphaned`) and
  was removed, and the row now reads `website_ask` / `people::ask` at 0.66,
  advisory. Five functions of one shape and one name family, and which pair
  is reported (and whether it gates) depends on how many there are: the
  clustering is unstable under additions as well as wrong here.
- **Resolution (0.1.134):** an argument-less fn without a receiver whose
  body only builds a value — `let` bindings, then a struct literal, an
  expression macro (`json!`, `vec!`), an array, a tuple or a literal, with no
  branch, loop, `?`, `return`, closure or `.await` anywhere — is a named
  value and is left out of `signature`, as a field getter is; a nullary fn
  that computes still clusters. The move under additions was the hand-off to
  `clones`: `us_entity_ask`, `parent::ask` and `enrich::ask` have
  token-identical bodies (each names its own module's `SYSTEM` and
  `schema()`), and `signature` leaves exact clones to `clones`, so the third
  copy took `us_entity_ask` out of the cluster. With presets out of
  `signature` altogether nothing is left to move. Atlaniq's own waiver for
  this report was already removed, so none turns orphaned. Tests:
  `concepts_treats_a_nullary_value_builder_as_a_constant`,
  `a_value_body_only_builds_a_value`.

### 2026-12-18 #113 — show (and every command) with `--scope tests`: a `#[test]` in an inline `#[cfg(test)] mod tests { … }` is not in the test scope — HuugeSched   [fixed in 0.1.135]

- **Version:** `unruster 0.1.134`
- **Command:** `unruster show painted_blocks_hide_the_hour_lines_and_the_now_line_is_red --scope tests`, from `~/projects/HuugeSched`
- **Row:** `note: no item named `painted_blocks_hide_the_hour_lines_and_the_now_line_is_red` in the scanned tree — but … is there in the code `--scope` excluded: fn screen::tests::painted_blocks_hide_the_hour_lines_and_the_now_line_is_red at src/screen/mod.rs:1498. Re-run with `--scope all`.` (exit 2). Same for `a_wall_without_a_pin_is_offered_one` in `famcal/src/pages.rs`'s inline test module; `an_account_made_on_the_pi_gets_its_pin_alone` in the file module `src/setup/tests.rs` is found.
- **Code:** `src/screen/mod.rs:1004` — `#[cfg(test)] mod tests { use super::*; … #[test] fn painted_blocks_…() { … } }` inside a production file.
- **Why it is wrong:** the help calls `--scope` "Test-code scope: production (default), tests, or all", and an inline `#[cfg(test)]` module is test code by every reading, the commonest kind in Rust. `--scope tests` leaves out production files whole (#92's resolution names the limit), so their inline test modules are in no scope but `all`, and the note says "the code `--scope` excluded" as if the user had narrowed it. Either `--scope tests` should parse the inline test modules of production files, or the help should say it covers only test files (`tests/`, `tests.rs`, files behind a gated `mod` line).
- **Waived meanwhile:** nothing (a missing capability; `--scope all` meanwhile).
- **Resolution (0.1.135):** `--scope tests` reads production files for their test code: items with a test attribute (`#[cfg(test)] mod tests { … }`, a `#[test]` or `#[cfg(test)]` item), and inline modules cut down to the test code they hold; a file only a `#[cfg(test)] mod x;` line reaches is kept whole, as #92 classifies it; a file with no test code leaves the scan. Both HuugeSched names now resolve (`screen::tests::painted_blocks_…` at `src/screen/mod.rs`, `pages::tests::a_wall_without_a_pin_is_offered_one` in famcal). The `--scope` help and the playbook say what test code inside a production file is. Test: `scope_tests_reads_the_inline_test_modules_of_production_files`.

### 2026-12-18 #114 — crate-versions (`config`): run from a crate folder inside a repository, the repository root's `unruster.kdl` is not read, and the row says to create it at the repository root, where it already is — FleetCptn (fltmgr)   [fixed in 0.1.135]

- **Version:** `unruster 0.1.134`
- **Command:** `unruster audit` (and `unruster audit --gating-only`), from `~/projects/FleetCptn/fltmgr`, the crate's own root and where fltmgr's CLAUDE.md release step 1 runs its gates; from `~/projects/FleetCptn`, the git repository's root, the same tree is clean (exit 0)
- **Row:** `crate-versions	1.00	config	-	-	no unruster.kdl names the fleet's crate list (FleetCptn fleet/standard/crates.kdl)	create unruster.kdl at the repository root: crates "../FleetCptn/fleet/standard/crates.kdl"	unruster.kdl:1` (exit 1)
- **Code:** `~/projects/FleetCptn/unruster.kdl` holds `crates "fleet/standard/crates.kdl"`; `fltmgr/` has `Cargo.toml` and `Cargo.lock` and no `unruster.kdl`. The global guidance says to run unruster "from the crate/workspace root", which for this repository's Rust part is `fltmgr/`.
- **Why it is wrong:** the row calls `.` "the repository root" and offers to create a second `unruster.kdl` there, though the repository (the git top level, whose `.gitignore` unruster already reads, #110) has one naming the list. Following the fix would put two settings files in one repository, the inner one with a path (`../FleetCptn/…`) that is wrong from there. Expected: when `.` is inside a git repository, `unruster.kdl` is looked up from `.` up to the top level (the nearest wins), as cargo finds its workspace; or, at least, the row says it looked only in `.` and names the file it saw higher up.
- **Waived meanwhile:** nothing (the gate runs from the repository root, where nothing gates; the release steps' audit was run there too).
- **Resolution (0.1.135):** the config is the nearest `unruster.kdl` from `.` up to the git repository's top (the nearest directory with a `.git`), as cargo finds its workspace; a tree in no repository reads only its own, as before. Its waivers are read from that file, and `toolchain@<dir>` keys count from its directory, so `toolchain@fltmgr` in FleetCptn's file holds from the top and from `fltmgr/`. From `FleetCptn/fltmgr`, `unruster crate-versions` reads `../unruster.kdl` and reports 0 findings against `../fleet/standard/crates.kdl`. When none is found, the row says it looked up to the repository's top. Test: `crate_versions_reads_the_repositorys_config_from_a_crate_folder`.

### 2026-12-18 #115 — near-clones: two one-call methods of different types that each bind one shared helper to their own algorithm (`sign_jwt(Algorithm::ES256, …)` and `sign_jwt(Algorithm::RS256, …)`) gate at 0.78 as clones — fleetcrypt   [fixed in 0.1.136]

- **Version:** `unruster 0.1.134` (0.1.135's changelog has nothing on near-clones)
- **Command:** `unruster audit --gating-only`, from `~/projects/fleetcrypt`
- **Row:** `near-clones	sign	0.78	2	2	30	ES256→RS256, "ES256 signing failed: the random number generator"→"RS256 signing failed in aws-lc-rs"	src/jwt.rs:115	jwt::Es256Key::sign	src/jwt.rs:216	jwt::Rs256Key::sign	free`
- **Code:** `src/jwt.rs:115` and `:216` (fleetcrypt, the commit after `aa54bd0`):

  ```rust
  impl Es256Key {
      pub fn sign(&self, claims: &Value, extra_header: &[(&str, Value)]) -> String {
          sign_jwt(Algorithm::ES256, &self.key, &self.kid, claims, extra_header)
              .unwrap_or_else(|| panic!("ES256 signing failed: the random number generator"))
      }
  }
  impl Rs256Key {
      pub fn sign(&self, claims: &Value, extra_header: &[(&str, Value)]) -> String {
          sign_jwt(Algorithm::RS256, &self.key, &self.kid, claims, extra_header)
              .unwrap_or_else(|| panic!("RS256 signing failed in aws-lc-rs"))
      }
  }
  ```

- **Why it is wrong:** the first version of `Rs256Key::sign` really was a near-clone (0.83, 77
  tokens), and the row was right then. Its repair, as `explain near-clones` gives it
  ("parameterize the difference"), pulled the shared body into `sign_jwt`. What gates now is
  each key type's binding of that helper to its own algorithm, plus its own panic text (what can
  fail differs: ECDSA's nonce, RSA nothing but memory). Nothing is left to extract: a shared
  function would take the same two constants. This is #101's case (two short wrappers of one
  helper in impls of different types), except that the bodies return a `String`, not
  `Ok(Self { … })`, so 0.1.127's rule for constructors does not rank them down. Expected: a pair
  under the short-body size, in impls of different types, whose whole body is one call to a
  helper both share (with its result unwrapped or `?`-ed) ranks down like #101's constructors:
  listed, not gating.
- **Waived meanwhile:** `// unruster: ok(near-clones/sign) 2026-12-18 — unruster FIELD_REPORTS 2026-12-18 #115` above `src/jwt.rs:115` (fleetcrypt).
- **Resolution (0.1.136):** #101's rule now covers both shapes of "each type binds shared code to its own constants": two short bodies (under 40 tokens) in impls of different types, where each either builds its own `Self` or is one call to the same helper. A body is "one call" when it is a single expression (no `;`) that opens with a call to a path naming no binding, no `self`/`Self` and no tuple constructor (`Ok`, `Some`), whatever is chained after it (`.unwrap_or_else(…)`). Such a pair is ranked down by 0.20 and stays listed: the reproduction scores 0.57, below the gate. Free fns of two modules with the same bodies still gate. fleetcrypt's waiver above `src/jwt.rs:115` turns orphaned (`unruster waivers --orphaned`). Test: `near_clones_ranks_down_two_types_binding_one_shared_helper`.

### 2026-12-18 #116 — crate-versions (`list`): `also tag="v0.9.1"` under a git crate is refused with "takes one version, tag or rev", though a tag is what it was given — FleetCptn (fleet/standard/crates.kdl)   [fixed in 0.1.137]

- **Version:** unruster 0.1.136
- **Command:** `unruster crate-versions --top 0`, run from a scratch crate whose `unruster.kdl` names a copy of
  `fleet/standard/crates.kdl` with fleetcrypt moved to v0.10.0 and the old tag kept as an `also`
- **Row:** ``1.00	list	-	-	`also` under `fleetcrypt` takes one version, tag or rev	fix the list entry (explain: crate-versions)	../list/crates.kdl:17``
- **Code:**

  ```kdl
  crate "fleetcrypt" tag="v0.10.0" {
      also tag="v0.9.1" reason="moving to v0.10.0"
  }
  ```

  `also "v0.9.1" reason="…"` (positional) is accepted, and a lock on `tag=v0.9.1` then passes.
- **Why it is wrong:** the crate is listed as `tag="v0.10.0"`, so `also tag="v0.9.1"` is the natural spelling,
  and the message ("takes one version, tag or rev") reads as if a `tag` were accepted. It is a misleading message,
  and possibly a parse gap. `unruster explain crate-versions` shows `also` only for a registry crate
  (`also "0.59.0"`), so nothing says how a git crate's `also` is written. Expected: either `also tag=` / `also rev=`
  are accepted for a git crate (symmetrical with its `crate` line), or the row names the form it takes
  (`also "v0.9.1" reason="…"`), and `explain` shows a git crate's `also`.
- **Waived meanwhile:** none; FleetCptn's list uses the positional form.
- **Resolution (0.1.137):** under a git crate (`tag=` or `rev=` on its line), `also` takes `tag="…"` or `rev="…"` as well as the positional form; a lock on that tag then passes. Refusals name the form: an unknown property says `unknown property `x`; it takes `also tag="<tag>" reason="…"` (or `rev=`, or the tag alone…)`, and `also tag=` under a registry crate says it takes one version, `also "<version>" reason="…"`. The playbook's list example shows `crate "fleetcrypt" tag="v0.10.0" { also tag="v0.9.1" reason=… }`. Test: `crate_versions_takes_a_git_crates_also_as_tag`.

### 2026-12-18 #117 — crate (`--need`): a git crate gets no upgrade path — FleetCptn   [fixed in 0.1.137]

- **Version:** unruster 0.1.136
- **Command:** `unruster crate fleetcrypt --need v0.10.0` and `unruster crate fleetcrypt --need 0.10.0 --top 0`,
  from `~/projects/FleetCptn`
- **Row:** the first is refused: `Error: --need takes a version, like 1.49.0 (got v0.10.0)`. The second prints only
  ``listed	fleetcrypt	git tag v0.9.1	the fleet's version: add `fleetcrypt = { git = "…", tag = "v0.9.1" }`	fleet/standard/crates.kdl``.
- **Code:** `fleet/standard/crates.kdl:16` (before the move): `crate "fleetcrypt" tag="v0.9.1"`. fleetcrypt v0.10.0
  was tagged on 2026-12-18. Twelve locks under `~/projects` hold `tag=v0.9.1` (YappityYap, Canary, HuugeSched,
  fleetcert, rdnf5, KeyMoot, Atlaniq, StoreBis, Merquette, FleetCptn/fltmgr, TorqStead, CodeBis), found by grepping
  the `Cargo.lock` files.
- **Why it is wrong:** the help says `--need <v>` above the list's version "prints the upgrade path: the list line
  to change and every repository on the list that locks an older version, with the command that moves it". For the
  fleet's own git crates, the ones that move most often, it prints neither, and it refuses the tag form the list
  itself uses. Missing capability: `--need` takes a tag (or rev) for a git crate and prints the list line and each
  lock on an older tag, with the fix `crate-versions` already prints (``set `tag = "v0.10.0"` … then cargo update -p
  fleetcrypt``). It would help to name the SDK crates that pin the old tag themselves (keymoot-*, storebis-*), since
  their consumers can't move before they do.
- **Waived meanwhile:** nothing (a missing capability); the locks were found by hand.
- **Resolution (0.1.137):** `--need` takes a git crate's tag (`v0.10.0`; `0.10.0` is read as `v0.10.0` when the list writes `v` tags) or rev, and prints the upgrade path:
  - a `list` row (`crate "fleetcrypt" tag="v0.10.0" { also tag="v0.9.1" reason="moving to v0.10.0" }` while the locks move), or `satisfied` when the list has moved already;
  - one `upgrade` row per lock on an older tag, with ``set `tag = "v0.10.0"` on `fleetcrypt` in its Cargo.toml, then cd … && cargo update -p fleetcrypt`` (`-p fleetcrypt@<version>` when the lock holds two), naming the crates in that lock that hold the old tag themselves ("after keymoot-verify, km-token move");
  - one `pinned` row per such crate fetched from git or a registry (`keymoot-keys`, `keymoot-verify`, `km-token` at `sdk-v0.3.0`, `storebis-seal` at `sdk-v0.2.0`), with the repositories that use it;
  - the `unheld` row, as for a registry crate.
  From FleetCptn, with the list on v0.10.0, it lists 11 locks (KeyMoot's is already on v0.10.0) and those four SDK crates. A registry crate's `--need` also takes `v1.49.0`. Test: `crate_need_prints_a_git_crates_upgrade_path`.

### 2026-12-18 #118 — dead-code: an `#[allow(dead_code, reason = …)]` on the enclosing `mod` is not honoured, though one on the item is — MotorSpass   [fixed in 0.1.138]

- **Version:** unruster 0.1.137
- **Command:** `unruster audit --gating-only` (and `unruster dead-code`), from `~/projects/MotorSpass`
- **Row:** `dead-code	impl-fn	pub	Firmware::motor::control::ControlLoop::step	Firmware/motor/src/control.rs:62`
- **Code:** `Firmware/motor/src/main.rs:16` declares `#[allow(dead_code, reason = "called from the ADC ISR once it exists")] mod control;`.
  Smallest reproduction (a bin crate):
  ```rust
  #[allow(dead_code, reason = "wired up later")]
  mod later {
      pub struct L;
      impl L { pub fn step(&self) {} }
      pub fn free() {}
  }
  mod item {
      pub struct I;
      impl I { #[allow(dead_code, reason = "wired up later")] pub fn step2(&self) {} }
  }
  fn main() { let _ = later::L; let _ = item::I; }
  ```
  `unruster dead-code` lists `later::L::step` and `later::free`, not `item::I::step2`; its footer says "`#[allow(dead_code)]` skipped".
- **Why it is wrong:** rustc applies a lint attribute on a module (inline or `mod x;` with the attribute on the declaration) to everything inside it, and that is how this repository records the verdict "not wired yet" for its pre-bring-up firmware. unruster honours the attribute only on the item itself, so the same recorded verdict gates once per fn in the module. Honour `allow(dead_code)`/`expect(dead_code)` inherited from enclosing modules (and the `impl` block), as rustc does.
- **Waived meanwhile:** `// unruster: ok(dead-code/step) … — unruster FIELD_REPORTS 2026-12-18 #118` above `Firmware/motor/src/control.rs:62`.
- **Resolution (0.1.138):** the index now counts the scopes enclosing an item that allow `dead_code`: the file's own `#![allow]`, an inline `mod` (its outer or inner attribute), a trait, an `impl` block (as before). A `mod x;` line that allows it — or sits in a module or file that does — makes the whole file allowed, and what that file declares in turn, when every `mod` line reaching it does (rustc's lint scoping; a file reached once with and once without the allow still reports). `expect(dead_code)` and the `unused` group count as `allow(dead_code)`. The reproduction lists nothing from `later` or `item`; MotorSpass's waiver above `Firmware/motor/src/control.rs:62` turns orphaned (`unruster waivers --orphaned`). Test: `dead_code_honours_an_allow_on_the_enclosing_module`.

### 2026-12-18 #119 — dead-code (`file`): modules declared by a local `macro_rules!` (`vendored!(block, brake, …)` expanding to `mod $m;`) are reported as dead files, and `--suggest-waivers` prints no waiver for them — MotorSpass   [fixed in 0.1.138]

- **Version:** unruster 0.1.137
- **Command:** `unruster audit --gating-only --suggest-waivers`, from `~/projects/MotorSpass`
- **Row:** six rows, e.g. `dead-code	file	-	block	Crates/ms-scurve/src/block.rs:1` (also `brake`, `position_third_step1`, `profile`, `roots`, `util`), with no `↳` waiver line under any of them. The footer names the blind spot: "2 macro body(ies) not analyzed — macro_rules! ×2; in … Crates/ms-scurve/src/lib.rs".
- **Code:** `Crates/ms-scurve/src/lib.rs:33-48`:
  ```rust
  macro_rules! vendored {
      ($($m:ident),*) => {
          $(
              #[allow(clippy::all, dead_code, unused_imports, reason = "vendored Ruckig code, kept close to upstream")]
              mod $m;
          )*
      };
  }
  vendored!(block, brake, position_third_step1, profile, roots, util);
  use block::Block;
  ```
  The crate builds and every one of those files is compiled; `lib.rs` uses `block::Block`, `profile::Profile`, `util::integrate` right below.
- **Why it is wrong:** the files are modules of the crate. A `macro_rules!` whose arm is a plain `$( … mod $m; )*` repetition, invoked in the same file, can be expanded syntactically; failing that, a `file` row should not gate when the parent file has a macro blind spot and a path in it (`use block::…`) names the module. Separately, a `file` row gets no `--suggest-waivers` line, so a verified false positive of this kind cannot be waived at all and the gate stays red.
- **Waived meanwhile:** nothing — no waiver is printed for a `file` row.
- **Resolution (0.1.138):** a `macro_rules!` of the same file whose arm's matcher is one `ident` fragment, alone or repeated with commas (`$($m:ident),*`), and whose body spells `mod $m;`, is expanded where it is called with a comma-separated list of identifiers: one `mod` per name, carrying the `allow(dead_code)` its attributes give (so the vendored files' unused items are allowed too, as in rustc). Other macro shapes stay a blind spot. A `file` row is now filed at the file's first code line under the module's name as key: `--suggest-waivers` prints `ok(dead-code/<module>)` to attach above that line, and the waiver scan reads files no `mod` reaches, so the waiver retires the row and shows in `waivers`. MotorSpass's six rows go; it carried no waiver. Test: `dead_code_reaches_modules_a_local_macro_declares_and_waives_file_rows`.

### 2026-12-18 #120 — crate-versions (`config`): a `crates` path relative to `unruster.kdl` does not resolve in a git worktree, so the gate fails in every worktree of the repository — Augrym   [fixed in 0.1.138]

- **Version:** unruster 0.1.137
- **Command:** `unruster audit --gating-only` (as `buildtools/check.sh` runs it), from the root of the worktree `~/projects/Augrym/.claude/worktrees/shared-listener-874355`, a `git worktree` of `~/projects/Augrym`
- **Row:** `crate-versions	1.00	config	-	-	the crate list ../FleetCptn/fleet/standard/crates.kdl does not read: No such file or directory (os error 2)	check the path (relative to unruster.kdl) and that FleetCptn is checked out beside this repository	unruster.kdl:1` (exit 1; `--suggest-waivers` offers `// unruster: ok(crate-versions/config) … — WHY?` in unruster.kdl, which would switch the check off for the main checkout too)
- **Code:** a repository `~/projects/A` whose `unruster.kdl` is `crates "../Fleet/crates.kdl"`, with `~/projects/Fleet/crates.kdl` present. From `~/projects/A` the audit reads the list. Then `git -C ~/projects/A worktree add .claude/worktrees/w` and run `unruster audit --gating-only` from `~/projects/A/.claude/worktrees/w`: the path resolves to `~/projects/A/.claude/worktrees/Fleet/crates.kdl` and the row above gates. Claude Code puts every worktree under `.claude/worktrees/<name>/`, so every worktree session's gate fails here.
- **Why it is wrong:** a missing capability. The list is beside the *repository*, not beside the checkout, and `unruster.kdl` can only say the former relatively. Resolving a relative `crates` path that does not exist from a linked worktree against the main worktree too (the parent of `git rev-parse --git-common-dir`, or `git worktree list --porcelain`'s first entry) would make the same `unruster.kdl` work in both. Failing that, `~`/`$HOME` in the path or an env override (e.g. `UNRUSTER_CRATES`) would do. The message could also say when the root is a linked worktree.
- **Waived meanwhile:** nothing. To run Augrym's gate from the worktree, a temporary symlink `~/projects/Augrym/.claude/worktrees/FleetCptn → ~/projects/FleetCptn` made the path resolve to the real list. It was removed after the run.
- **Resolution (0.1.138):** when the `crates` path is relative and does not exist, and `unruster.kdl`'s directory is in a linked git worktree (`git rev-parse --show-toplevel` is not the parent of `--git-common-dir`), the path is read from the same directory of the main worktree; rows from the list then name it by that path. When it is missing there too, the `config` row says so: `…; this is a linked git worktree, and the main worktree's <path> does not read either`. The same `unruster.kdl` works from the main checkout and from every `.claude/worktrees/<name>/`. Augrym had no waiver; its symlink workaround is no longer needed. Test: `crate_versions_reads_a_relative_list_from_a_linked_worktree`.

### 2026-12-18 #121 — enum-coverage: a match on an enum imported under an alias (`use pgv_txn::{Effect as Step}`) is checked against another crate's enum of the alias's name (`pgv_sql`'s parser `Step`) — pg_vitess   [fixed in 0.1.138]

- **Version:** `unruster 0.1.137`
- **Command:** `unruster audit --gating-only`, from `~/projects/pg_vitess`
- **Row:** `enum-coverage	Step	0.50	1/2	Done	NeedToken	crates/serve/src/sharded/ending.rs:316	crates::serve::sharded::ending::Sharded::drive_ending`
- **Code:** `crates/serve/src/sharded/ending.rs:17` imports `use pgv_txn::{…, Effect as Step, …};`
  and the match at line 316 covers all three variants of `pgv_txn::Effect`
  (`Step::Send { .. }`, `Step::Discard { .. }`, `Step::Done(..)`). The workspace has an
  unrelated `enum Step { Done, NeedToken }` in `crates/sql/src/parser.rs:690`, of a crate
  `pgv-serve` does not depend on. Smallest form:
  ```rust
  // crate a
  pub enum Effect { Send, Discard, Done }
  // crate b, in the same workspace
  pub enum Step { Done, NeedToken }
  // crate c, depending on a only
  use a::Effect as Step;
  fn f(s: Step) { match s { Step::Send => {}, Step::Discard => {}, Step::Done => {} } }
  ```
- **Why it is wrong:** the match is exhaustive over the enum the name means in that file
  (`rustc` checks it); the row names variants of an enum the file never sees. The alias
  in the `use` should resolve `Step` to `pgv_txn::Effect` (or, failing that, the row should
  be marked approximate and not gate).
- **Waived meanwhile:** the waiver `--suggest-waivers` prints, above
  `crates/serve/src/sharded/ending.rs:316`, naming this entry.
- **Resolution (0.1.138):** the enum-site collector (shared by `enum-coverage`, `parallel-matches`, `catch-all-arms` and `divergence`) reads each file's `use … as …` lines: under `use a::Effect as Step`, `Step::V` counts as a site of `Effect`, and a bare `Step::V` is no site of any `enum Step`; a qualified `parser::Step::V` still is. The reproduction's exhaustive match makes no row, and a partial one there is scored against `Effect` (1/3). A rename also roots the alias's import for the crate-disambiguation of #71/#73. pg_vitess's waiver above `crates/serve/src/sharded/ending.rs:316` turns orphaned. Test: `enum_coverage_resolves_a_use_as_alias_to_the_enum_it_names`.

### 2026-12-22 #122 — missing check: a second pool connection is asked for while a transaction is open — Atlaniq   [fixed in 0.1.139]

- **Version:** `unruster 0.1.138`
- **Command:** `unruster audit --gating-only`, from the repository root
- **Row:** none (a miss: no check looks for it)
- **Code:** Atlaniq `Server/Harbor/src/digest.rs` `Digests::run` and `Server/Harbor/src/services/lists.rs` `resolve`, both at `2254196`:

  ```rust
  let mut tx = self.pool.begin().await?;
  let through = newest_change(&self.pool).await?; // a second connection
  let read = Read::gather(&self.pool, &scope).await?; // and more, inside
  made(&mut *tx, &scope, through).await?;
  tx.commit().await?;
  ```

- **Why it is wrong:** between `begin()` and `commit()`/`rollback()`/`drop(tx)` the task holds one connection and awaits another from the same pool. With as many such tasks as the pool has connections, each waits for the others until the acquire timeout: Atlaniq's worker (pool 4, three jobs and a listener) stalled for 30 s at a time and its jobs died. A check could flag an awaited call that is given the pool `tx` came from (`&self.pool`, `&pool`, a clone of it) while `tx` is alive. Not findings: the pool used after the commit, and after `drop(tx)` in a branch (Atlaniq `Server/Harbor/src/services/console.rs` `withdraw`). A helper method that uses `self.pool` itself is the harder half, and may be best effort.
- **Waived meanwhile:** nothing; both places are fixed in Atlaniq.
- **Resolution (0.1.139):** a new check, `pool-in-transaction`, in the `audit` battery. It walks each fn in evaluation order and keeps the connections held at each point: from `begin()`, `acquire()`, `get()` or a fn of the tree returning a `Transaction`, until `commit()`, `rollback()`, `drop(tx)`, any other move or the end of the block, on the branch where that happens. A `given` row (0.90, gates) is an awaited call handed the pool the held connection came from, or made on it, through borrows, clones and `let` aliases. A `helper` row (0.50, does not gate) is an awaited call that reaches the pool inside, any number of calls deep, found by name and declared type. At `2254196` it reports `digest.rs:238` and `:241`, `lists.rs:598` and `:620`, and nothing else; `withdraw` is silent. Over 47 repositories it gives 15 `given` rows in 5 of them, all read by hand and all real, which is why they gate. Waive with `ok(pool-in-transaction/given)` or `/helper`. Not seen: a future stored and awaited later, a stream (`query.fetch(&pool)`), `Repo::new(&pool).load().await`, a transaction run by a closure, a spawned task waited for through its handle, helpers behind `dyn Trait` or a generic (`explain pool-in-transaction` lists them). Tests: `a_second_connection_is_reported_only_while_one_is_held`, `audit_gates_the_calls_given_the_pool`, `a_second_connection_can_be_waived_and_explained`.

### 2026-12-23 #123 — enum-coverage: a match on an enum imported under an alias (`use …::subject::Key as S`) is counted as a site of any enum of the original name, whatever its path (perhaps the fix of #121 the other way round) — KeelRoad   [fixed in 0.1.139]

- **Version:** unruster 0.1.138 (not run with 0.1.137; that the fix of #121 brought it is a guess from its resolution)
- **Command:** `unruster audit --gating-only`, from `~/projects/KeelRoad` (main, a70fe1f8)
- **Row:** `enum-coverage	Key	0.67	2/3	Email,Phone	Party	Server/Bosun/src/domain/privacy/mod.rs:114	Server::Bosun::domain::privacy::Key::from_proto` and `enum-coverage	Kind	0.50	1/2	Quote	Order	Server/Quay/src/landing.rs:307	Server::Quay::landing::PageBody`
- **Code:**
  ```rust
  // privacy/mod.rs has its own `enum Key { Email, Phone, Party }`
  use kr_proto::keelroad::privacy::v1::subject::Key as S; // Email, Phone, PartyId
  match subject.and_then(|s| s.key.as_ref()) {
      Some(S::Email(e)) => Key::email(e),
      Some(S::Phone(p)) => phone(p).map(Key::Phone),
      Some(S::PartyId(id)) => id_of(id).map(Key::Party),
      None => Err(…),
  }
  ```
  and in `Server/Quay/src/landing.rs`, `PageKind` (an alias of a generated `Kind` with `Block`, `Hero`, `Quote`, `Form`) against an unrelated two-variant `Kind { Order, Quote }`.
- **Why it is wrong:** both matches are exhaustive over the generated enum the alias names, by its full path in another crate; the row measures them against a local enum that only shares the last segment, though the match names variants it does not have (`PartyId`, `Hero`). The alias's path, or a variant the candidate lacks, should rule the candidate out.
- **Waived meanwhile:** `enum-coverage/Key::Party` above `privacy/mod.rs:114` and `enum-coverage/Kind::Order` above `landing.rs:307`, on KeelRoad's branch `keymoot-federation`
- **Resolution (0.1.139):** the guess was right: 0.1.137 has neither row at a70fe1f8, and 0.1.138 adds both, with three more of the kind (`mkt_audience.rs:773`, `report/export.rs:346` and `:362`), because #121's fix turned the alias into the enum's original name and dropped its path. The enum-site collector (shared by `enum-coverage`, `parallel-matches`, `catch-all-arms` and `divergence`) now follows the alias's whole import path, through re-exports and facade crates, to a definition in the tree; when there is none, the match is no site of a local enum of that name. A definition that lacks a variant the match names is ruled out too, alias or not. #121's own case is unchanged. Limit: a dependency renamed in Cargo.toml (`package = "…"`) is not followed, so an import through it counts as outside the tree. KeelRoad's waivers above `privacy/mod.rs:114` and `landing.rs:307` turn orphaned. Test: `an_alias_of_an_enum_outside_the_tree_is_not_the_local_enum_of_its_name`.
