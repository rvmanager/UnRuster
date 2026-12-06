//! A Leptos portal in miniature: every helper below is reached only from
//! inside a `view!` or a `json!` body, in the shapes KeelRoad and KnowBr write.

pub struct Row {
    pub label: String,
    pub cents: i64,
    pub hidden: bool,
}

fn shown_label(r: &Row) -> String {
    r.label.clone()
}

fn on_press(n: i64) -> i64 {
    n + 1
}

fn dollars(c: i64) -> f64 {
    c as f64 / 100.0
}

fn is_current(id: i64) -> bool {
    id == 0
}

fn row_key(r: &Row) -> i64 {
    r.cents
}

fn json_only(r: &Row) -> i64 {
    r.cents
}

fn nested_json(r: &Row) -> bool {
    r.hidden
}

fn never_called() -> i64 {
    42
}

#[component]
fn RowCard(row: Row) -> impl IntoView {
    view! { <li class="row">{shown_label(&row)}<b>{row.cents}</b></li> }
}

#[component]
pub fn Page(rows: Vec<Row>, grant: i64) -> impl IntoView {
    let set = |x: i64| x;
    view! {
        <ul class="rows" on:click=move |_| { set(on_press(1)); } class:here=move || is_current(grant)>
            <For each=move || rows.clone() key=|r| row_key(r) let:item>
                {view! { <RowCard row=item/> }}
            </For>
        </ul>
        <p prop:value=move || dollars(5) attr:class="quiet"/>
        <Confirm grant/>
    }
}

#[component]
fn Confirm(grant: i64) -> impl IntoView {
    view! { <span>{grant}</span> }
}

pub fn payload(r: &Row) -> String {
    serde_json::json!({
        "cents": json_only(r),
        "facts": [ { "label": "Hidden", "value": nested_json(r) } ],
        "kind": null,
    })
    .to_string()
}
