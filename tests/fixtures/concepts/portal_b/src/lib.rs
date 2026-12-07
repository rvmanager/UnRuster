//! FIELD_REPORTS 2026-12-06 #18: another portal's Leptos entry points.

pub fn shell(options: LeptosOptions) -> impl IntoView {
    let style = PageStyle { stylesheet: "/pkg/portal_b.css", css: PORTAL_B_CSS, external: None };
    document(&options, style, view! { <App/> })
}

#[component]
pub fn App() -> impl IntoView {
    view! { <Router><nav>"Sponsors"</nav><main><Routes/></main></Router> }
}
