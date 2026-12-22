//! Sign-in (browser cookies), sign-out and the account menu.

use crate::auth::Cookies;
use crate::innertube::{Auth, ClientKind};
use crate::parse::pages;
use crate::{Account, Error, Result, Ytm};
use serde_json::json;

impl Ytm {
    /// Signs in with what someone pasted: a Netscape `cookies.txt` exported from a browser signed
    /// in to music.youtube.com, or a `Cookie:` header. See [`Ytm::set_cookie_header`].
    pub async fn set_pasted_cookies(&self, text: &str) -> Result<()> {
        self.sign_in(Cookies::parse(text)?).await
    }

    /// Signs in with a `Cookie:` header value copied from the browser's dev tools. The cookies
    /// are checked against music.youtube.com (they must be signed in), then saved (mode 0600).
    /// On failure the previous session stays.
    pub async fn set_cookie_header(&self, header: &str) -> Result<()> {
        self.sign_in(Cookies::from_header(header)?).await
    }

    async fn sign_in(&self, cookies: Cookies) -> Result<()> {
        let _g = self.inner.auth_lock.lock().await;
        let previous = self.cookies().map(|c| (*c).clone());
        self.it().set_cookies(Some(cookies.clone())).await;
        let cfg = match self.it().reload_ytcfg().await {
            Ok(c) if c.logged_in => c,
            Ok(_) => {
                self.it().set_cookies(previous).await;
                return Err(Error::Auth("music.youtube.com does not see these cookies as signed in".into()));
            }
            Err(e) => {
                self.it().set_cookies(previous).await;
                return Err(e);
            }
        };
        tracing::info!("ytm: signed in (auth user {})", cfg.session_index.as_deref().unwrap_or("0"));
        self.inner.store.save(&cookies)?;
        Ok(())
    }

    /// Forgets the cookies (file and client).
    pub async fn sign_out(&self) -> Result<()> {
        let _g = self.inner.auth_lock.lock().await;
        self.inner.store.clear()?;
        self.it().set_cookies(None).await;
        Ok(())
    }

    /// Whether cookies are set and (when the page could be read) YTM sees them as signed in.
    pub async fn is_signed_in(&self) -> bool {
        if self.cookies().is_none() {
            return false;
        }
        let cfg = self.it().ytcfg().await;
        !cfg.from_page || cfg.logged_in
    }

    /// The signed-in account's name, handle and avatar; `None` when signed out or on error.
    pub async fn account(&self) -> Option<Account> {
        self.account_checked().await.unwrap_or_else(|e| {
            tracing::warn!("ytm: account menu: {e}");
            None
        })
    }

    /// Like [`Ytm::account`], but YouTube not seeing a session is `Ok(None)` and a failed request
    /// (offline, a server error) is an error, so a caller can tell the two apart.
    pub async fn account_checked(&self) -> Result<Option<Account>> {
        if self.cookies().is_none() {
            return Ok(None);
        }
        match self.it().post(ClientKind::WebRemix, "account/account_menu", json!({}), Auth::Required).await {
            Ok(v) => Ok(pages::account(&v)),
            Err(Error::NotSignedIn) => Ok(None),
            Err(e) => Err(e),
        }
    }
}
