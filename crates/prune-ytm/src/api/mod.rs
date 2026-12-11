//! `Ytm`'s methods, one file per capability.

pub mod account;
pub mod browse;
pub mod explore;
pub mod home;
pub mod library;
pub mod search;
pub mod watch;
pub mod write;

use crate::innertube::{Auth, ClientKind};
use crate::parse::browse::list;
use crate::{Result, Ytm};
use prune_core::Item;
use serde_json::{Value, json};

/// Pages a list fetch follows at most, whatever the limit.
const MAX_PAGES: usize = 40;

impl Ytm {
    pub(crate) async fn browse_id(&self, browse_id: &str, auth: Auth) -> Result<Value> {
        self.it()
            .post(
                ClientKind::WebRemix,
                "browse",
                json!({ "browseId": browse_id }),
                auth,
            )
            .await
    }

    pub(crate) async fn browse_continuation(&self, token: &str, auth: Auth) -> Result<Value> {
        self.it()
            .post(
                ClientKind::WebRemix,
                "browse",
                json!({ "continuation": token }),
                auth,
            )
            .await
    }

    /// A list page (library, history) and its continuations, up to `limit` items.
    pub(crate) async fn browse_list(
        &self,
        browse_id: &str,
        auth: Auth,
        limit: usize,
    ) -> Result<Vec<Item>> {
        let (mut items, mut token) = list(&self.browse_id(browse_id, auth).await?);
        for _ in 0..MAX_PAGES {
            let Some(t) = token.take().filter(|_| items.len() < limit) else {
                break;
            };
            let (more, next) = list(&self.browse_continuation(&t, auth).await?);
            if more.is_empty() {
                break;
            }
            items.extend(more);
            token = next;
        }
        items.truncate(limit);
        Ok(items)
    }
}
