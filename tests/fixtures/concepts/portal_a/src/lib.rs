//! FIELD_REPORTS 2026-12-06 #18: a portal's Leptos entry points.

pub fn shell(options: LeptosOptions) -> impl IntoView {
    let style = PageStyle { stylesheet: "/pkg/portal_a.css", css: PORTAL_A_CSS, external: None };
    document(&options, style, view! { <App/> })
}

#[component]
pub fn App() -> impl IntoView {
    view! { <main>"portal a"</main> }
}
