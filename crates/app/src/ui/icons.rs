//! Icons on a 24-point grid, drawn with one line width.

use rune::Icon;

macro_rules! icons {
    ($($name:ident = $body:literal;)*) => {$(
        pub static $name: Icon = Icon {
            name: stringify!($name),
            view: 24.0,
            body: concat!(
                r#"<g fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">"#,
                $body,
                "</g>"
            ),
        };
    )*};
}

icons! {
    MICROPHONE = r#"<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5 11a7 7 0 0 0 14 0M12 18v3"/>"#;
    MICROPHONE_OFF = r#"<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5 11a7 7 0 0 0 14 0M12 18v3M4 3l16 18"/>"#;
    SPEAKER = r#"<path d="M4 9.5v5h3.5L12 18.5v-13L7.5 9.5z"/><path d="M15.5 9a4.2 4.2 0 0 1 0 6M18.2 6.5a8 8 0 0 1 0 11"/>"#;
    SPEAKER_OFF = r#"<path d="M4 9.5v5h3.5L12 18.5v-13L7.5 9.5z"/><path d="M16 9.5l5 5M21 9.5l-5 5"/>"#;
    MOUSE = r#"<path d="M6 3.5l12.5 9.2-5.6.9-3.3 4.9z"/><path d="M13 14l2.8 6"/>"#;
    MOUSE_OFF = r#"<path d="M6 3.5l12.5 9.2-5.6.9-3.3 4.9z"/><path d="M13 14l2.8 6M20 4.5L4 20.5"/>"#;
    PEN = r#"<path d="M4 20l1-4.5L16.5 4a2.1 2.1 0 0 1 3 0l.5.5a2.1 2.1 0 0 1 0 3L8.5 19z"/><path d="M14.5 6l3.5 3.5"/>"#;
    ARROW = r#"<path d="M5 19L19 5M9.5 5H19v9.5"/>"#;
    BOX = r#"<rect x="4" y="6" width="16" height="12" rx="1.5"/>"#;
    UNDO = r#"<path d="M8.5 5L4 9.5 8.5 14"/><path d="M4 9.5h10a5.5 5.5 0 0 1 0 11h-3"/>"#;
    TRASH = r#"<path d="M4.5 7h15M9.5 7V4.5h5V7M6.5 7l1 13h9l1-13"/>"#;
    SETTINGS = r#"<path d="M4 7h9M18 7h2M4 17h2M11 17h9"/><circle cx="15.5" cy="7" r="2.5"/><circle cx="8.5" cy="17" r="2.5"/>"#;
    CLOSE = r#"<path d="M6 6l12 12M18 6L6 18"/>"#;
    PAUSE = r#"<path d="M9 5.5v13M15 5.5v13"/>"#;
    PLAY = r#"<path d="M8 5.5v13l10.5-6.5z"/>"#;
    FOLDER = r#"<path d="M3.5 18.5v-13h6l2 2.5h9v10.5z"/>"#;
    COPY = r#"<rect x="8.5" y="8.5" width="11.5" height="11.5" rx="2"/><path d="M15.5 8.5V4H4v11.5h4.5"/>"#;
    VIDEOS = r#"<rect x="3.5" y="5" width="17" height="14" rx="2"/><path d="M10 9v6l5-3z"/>"#;
    CUT = r#"<circle cx="6.5" cy="6.5" r="2.5"/><circle cx="6.5" cy="17.5" r="2.5"/><path d="M8.6 8L20 17.5M8.6 16L20 6.5"/>"#;
}
