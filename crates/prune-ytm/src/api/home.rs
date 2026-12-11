//! The home feed.

use crate::innertube::{Auth, ClientKind};
use crate::parse::pages;
use crate::{Feed, Result, Ytm};
use serde_json::json;

/// YTM serves the home feed a few shelves at a time; fill the first screen.
const MIN_HOME_SHELVES: usize = 6;
const MAX_HOME_PAGES: usize = 4;

impl Ytm {
    /// The home feed's first shelves (personalized when signed in). `Feed::continuation` goes to
    /// [`Ytm::home_more`].
    pub async fn home(&self) -> Result<Feed> {
        let v = self
            .it()
            .post(
                ClientKind::WebRemix,
                "browse",
                json!({ "browseId": "FEmusic_home" }),
                Auth::IfSignedIn,
            )
            .await?;
        let mut feed = pages::feed(&v);
        for _ in 1..MAX_HOME_PAGES {
            if feed.shelves.len() >= MIN_HOME_SHELVES {
                break;
            }
            let Some(c) = feed.continuation.take() else {
                break;
            };
            let more = self.home_more(&c).await?;
            feed.shelves.extend(more.shelves);
            feed.continuation = more.continuation;
        }
        Ok(feed)
    }

    /// More home shelves.
    pub async fn home_more(&self, continuation: &str) -> Result<Feed> {
        let v = self
            .it()
            .post(
                ClientKind::WebRemix,
                "browse",
                json!({ "continuation": continuation }),
                Auth::IfSignedIn,
            )
            .await?;
        Ok(pages::feed(&v))
    }
}
