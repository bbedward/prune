//! Prune's icons, drawn on a 24-point grid.

use rune::Icon;

macro_rules! icon {
    ($name:ident, $id:literal, $body:literal) => {
        pub static $name: Icon = Icon { name: $id, view: 24.0, body: $body };
    };
}

icon!(
    PLAY,
    "prune-play",
    r#"<path d="M8 5.5v13a.8.8 0 0 0 1.2.7l10.2-6.5a.8.8 0 0 0 0-1.4L9.2 4.8A.8.8 0 0 0 8 5.5Z" fill="currentColor"/>"#
);
icon!(
    PAUSE,
    "prune-pause",
    r#"<rect x="6.5" y="5" width="4" height="14" rx="1" fill="currentColor"/><rect x="13.5" y="5" width="4" height="14" rx="1" fill="currentColor"/>"#
);
icon!(
    NEXT,
    "prune-next",
    r#"<path d="M5 6.2v11.6a.7.7 0 0 0 1.1.6l8.4-5.8a.7.7 0 0 0 0-1.2L6.1 5.6A.7.7 0 0 0 5 6.2Z" fill="currentColor"/><rect x="16.5" y="5.5" width="2.5" height="13" rx="1" fill="currentColor"/>"#
);
icon!(
    PREV,
    "prune-prev",
    r#"<path d="M19 6.2v11.6a.7.7 0 0 1-1.1.6l-8.4-5.8a.7.7 0 0 1 0-1.2l8.4-5.8a.7.7 0 0 1 1.1.6Z" fill="currentColor"/><rect x="5" y="5.5" width="2.5" height="13" rx="1" fill="currentColor"/>"#
);
icon!(
    SHUFFLE,
    "prune-shuffle",
    r#"<path d="M4 7h3.2c1.6 0 3 .8 3.9 2.1l1.8 2.8c.9 1.3 2.3 2.1 3.9 2.1H20M4 17h3.2c1.4 0 2.6-.6 3.5-1.6M14.3 8.6c.8-1 2-1.6 3.3-1.6H20M17.5 4.5 20 7l-2.5 2.5M17.5 14.5 20 17l-2.5 2.5" stroke="currentColor" stroke-width="1.8" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    REPEAT,
    "prune-repeat",
    r#"<path d="M5 11V9.5A2.5 2.5 0 0 1 7.5 7H19M16.5 4.5 19 7l-2.5 2.5M19 13v1.5a2.5 2.5 0 0 1-2.5 2.5H5M7.5 19.5 5 17l2.5-2.5" stroke="currentColor" stroke-width="1.8" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    REPEAT_ONE,
    "prune-repeat-one",
    r#"<path d="M5 11V9.5A2.5 2.5 0 0 1 7.5 7H19M16.5 4.5 19 7l-2.5 2.5M19 13v1.5a2.5 2.5 0 0 1-2.5 2.5H5M7.5 19.5 5 17l2.5-2.5" stroke="currentColor" stroke-width="1.8" fill="none" stroke-linecap="round" stroke-linejoin="round"/><path d="M11.2 10.6 12.4 10v4.2" stroke="currentColor" stroke-width="1.5" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    LIKE,
    "prune-like",
    r#"<path d="M7 10v9H4.8a.8.8 0 0 1-.8-.8v-7.4a.8.8 0 0 1 .8-.8H7Zm0 0 3.6-6.2a1.6 1.6 0 0 1 2.9 1.2L12.8 9h5.4a1.8 1.8 0 0 1 1.8 2.1l-1.2 6.4A1.8 1.8 0 0 1 17 19H7" stroke="currentColor" stroke-width="1.6" fill="none" stroke-linejoin="round"/>"#
);
icon!(
    LIKE_ON,
    "prune-like-on",
    r#"<path d="M7 10v9H4.8a.8.8 0 0 1-.8-.8v-7.4a.8.8 0 0 1 .8-.8H7Zm0 0 3.6-6.2a1.6 1.6 0 0 1 2.9 1.2L12.8 9h5.4a1.8 1.8 0 0 1 1.8 2.1l-1.2 6.4A1.8 1.8 0 0 1 17 19H7Z" fill="currentColor"/>"#
);
icon!(
    DISLIKE,
    "prune-dislike",
    r#"<path d="M17 14V5h2.2a.8.8 0 0 1 .8.8v7.4a.8.8 0 0 1-.8.8H17Zm0 0-3.6 6.2a1.6 1.6 0 0 1-2.9-1.2l.7-4H5.8A1.8 1.8 0 0 1 4 12.9l1.2-6.4A1.8 1.8 0 0 1 7 5h10" stroke="currentColor" stroke-width="1.6" fill="none" stroke-linejoin="round"/>"#
);
icon!(
    DISLIKE_ON,
    "prune-dislike-on",
    r#"<path d="M17 14V5h2.2a.8.8 0 0 1 .8.8v7.4a.8.8 0 0 1-.8.8H17Zm0 0-3.6 6.2a1.6 1.6 0 0 1-2.9-1.2l.7-4H5.8A1.8 1.8 0 0 1 4 12.9l1.2-6.4A1.8 1.8 0 0 1 7 5h10Z" fill="currentColor"/>"#
);
icon!(
    VOLUME,
    "prune-volume",
    r#"<path d="M4 9.5v5a.5.5 0 0 0 .5.5H8l4.2 3.6a.5.5 0 0 0 .8-.4V5.8a.5.5 0 0 0-.8-.4L8 9H4.5a.5.5 0 0 0-.5.5Z" fill="currentColor"/><path d="M16 9a4 4 0 0 1 0 6M18.5 6.5a7.5 7.5 0 0 1 0 11" stroke="currentColor" stroke-width="1.7" fill="none" stroke-linecap="round"/>"#
);
icon!(
    MUTED,
    "prune-muted",
    r#"<path d="M4 9.5v5a.5.5 0 0 0 .5.5H8l4.2 3.6a.5.5 0 0 0 .8-.4V5.8a.5.5 0 0 0-.8-.4L8 9H4.5a.5.5 0 0 0-.5.5Z" fill="currentColor"/><path d="m16 9.5 5 5m0-5-5 5" stroke="currentColor" stroke-width="1.7" fill="none" stroke-linecap="round"/>"#
);
icon!(
    QUEUE,
    "prune-queue",
    r#"<path d="M4 6h12M4 11h12M4 16h7" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><path d="M15 14.2v5.6a.5.5 0 0 0 .8.4l4-2.8a.5.5 0 0 0 0-.8l-4-2.8a.5.5 0 0 0-.8.4Z" fill="currentColor"/>"#
);
icon!(
    LYRICS,
    "prune-lyrics",
    r#"<path d="M5 5.5h14M5 10h10M5 14.5h7" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><circle cx="16.5" cy="17.5" r="2.2" stroke="currentColor" stroke-width="1.6" fill="none"/><path d="M18.7 17.5V11l2.3.8" stroke="currentColor" stroke-width="1.6" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    HOME,
    "prune-home",
    r#"<path d="M4.5 10.5 12 4.5l7.5 6V19a.5.5 0 0 1-.5.5h-4.5v-5h-5v5H5a.5.5 0 0 1-.5-.5v-8.5Z" stroke="currentColor" stroke-width="1.7" fill="none" stroke-linejoin="round"/>"#
);
icon!(
    EXPLORE,
    "prune-explore",
    r#"<circle cx="12" cy="12" r="8" stroke="currentColor" stroke-width="1.7" fill="none"/><path d="m15.5 8.5-2 5-5 2 2-5 5-2Z" stroke="currentColor" stroke-width="1.5" fill="none" stroke-linejoin="round"/>"#
);
icon!(
    LIBRARY,
    "prune-library",
    r#"<rect x="4" y="4.5" width="3.5" height="15" rx="1" stroke="currentColor" stroke-width="1.6" fill="none"/><rect x="9.5" y="4.5" width="3.5" height="15" rx="1" stroke="currentColor" stroke-width="1.6" fill="none"/><path d="m15.2 5.6 3.3-1 3.5 14.2-3.3 1-3.5-14.2Z" stroke="currentColor" stroke-width="1.6" fill="none" stroke-linejoin="round"/>"#
);
icon!(
    SEARCH,
    "prune-search",
    r#"<circle cx="10.5" cy="10.5" r="6" stroke="currentColor" stroke-width="1.8" fill="none"/><path d="m15 15 4.5 4.5" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#
);
icon!(
    SETTINGS,
    "prune-settings",
    r#"<circle cx="12" cy="12" r="3" stroke="currentColor" stroke-width="1.7" fill="none"/><path d="M12 3.5v2.2M12 18.3v2.2M3.5 12h2.2M18.3 12h2.2M6 6l1.6 1.6M16.4 16.4 18 18M6 18l1.6-1.6M16.4 7.6 18 6" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#
);
icon!(
    PLUGINS,
    "prune-plugins",
    r#"<path d="M9 4.5h2.5a1.5 1.5 0 0 1 3 0H17a.5.5 0 0 1 .5.5v3.5a1.5 1.5 0 0 1 0 3V15a.5.5 0 0 1-.5.5h-3.5a1.5 1.5 0 0 0-3 0H7a.5.5 0 0 1-.5-.5v-3.5a1.5 1.5 0 0 0 0-3V5a.5.5 0 0 1 .5-.5h2Z" stroke="currentColor" stroke-width="1.6" fill="none" stroke-linejoin="round" transform="translate(0 2)"/>"#
);
icon!(
    BACK,
    "prune-back",
    r#"<path d="M14.5 6 8.5 12l6 6" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    FORWARD,
    "prune-forward",
    r#"<path d="m9.5 6 6 6-6 6" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    RADIO,
    "prune-radio",
    r#"<circle cx="12" cy="12" r="2" fill="currentColor"/><path d="M8.2 8.2a5.4 5.4 0 0 0 0 7.6M15.8 8.2a5.4 5.4 0 0 1 0 7.6M5.6 5.6a9 9 0 0 0 0 12.8M18.4 5.6a9 9 0 0 1 0 12.8" stroke="currentColor" stroke-width="1.6" fill="none" stroke-linecap="round"/>"#
);
icon!(
    PLAY_NEXT,
    "prune-play-next",
    r#"<path d="M4 7h10M4 12h10M4 17h6" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><path d="M17 15v-6m-3 3h6" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#
);
icon!(
    CLOSE,
    "prune-close",
    r#"<path d="m6.5 6.5 11 11m0-11-11 11" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#
);
icon!(
    MUSIC,
    "prune-music",
    r#"<path d="M9 17.5V6.2l10-2v11" stroke="currentColor" stroke-width="1.7" fill="none" stroke-linejoin="round"/><circle cx="6.8" cy="17.5" r="2.3" fill="currentColor"/><circle cx="16.8" cy="15.2" r="2.3" fill="currentColor"/>"#
);
