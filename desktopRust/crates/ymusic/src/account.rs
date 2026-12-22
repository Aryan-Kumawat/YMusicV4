//! Who is signed in, as the JVM AccountController keeps it: derived from the engine's cookie-only
//! gate, with the account card cached beside it. The cookies themselves live in the shared jar.

use gpui_kit::*;
use ym_common::log::Logger;
use ym_engine::yt::YtAccountInfo;

use crate::graph::{AppGraph, on_core};
use crate::signin::AccountChanged;

/// The app's one [`AccountController`], for any view to read or observe.
pub struct Accounts(pub Entity<AccountController>);

impl Global for Accounts {}

pub struct AccountController {
    pub signed_in: bool,
    /// Present after the provider has confirmed the session.
    pub account: Option<YtAccountInfo>,
    /// False until the startup probe (or a post-sign-in fetch) finishes.
    pub profile_ready: bool,
    pub profile_error: Option<String>,
    revision: u64,
    log: Logger,
}

impl EventEmitter<AccountChanged> for AccountController {}

impl AccountController {
    /// Probes the saved jar at once, so a signed-in user comes back signed in.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let log = cx.global::<AppGraph>().log.fork("login");
        let controller =
            Self { signed_in: false, account: None, profile_ready: false, profile_error: None, revision: 0, log };
        controller.probe(false, cx);
        controller
    }

    pub fn global(cx: &App) -> Entity<AccountController> {
        cx.global::<Accounts>().0.clone()
    }

    fn probe(&self, refresh: bool, cx: &mut Context<Self>) {
        let revision = self.revision;
        let (engine, log) = (cx.global::<AppGraph>().engine(), self.log.clone());
        let probe = on_core(cx, async move {
            if !engine.login_status(&log).await? {
                return Ok(None);
            }
            if refresh {
                engine.refresh_session(&log).await?;
            }
            engine.account_info(true, &log).await.map(Some)
        });
        cx.spawn(async move |this, cx| {
            let result = probe.await;
            this.update(cx, |controller, cx| {
                if controller.revision != revision {
                    return;
                }
                match result {
                    Some(Ok(Some(account))) if !account.signed_in => {
                        controller.sign_out(cx);
                        return;
                    }
                    Some(Ok(account)) => {
                        controller.signed_in = account.is_some();
                        controller.account = account;
                    }
                    Some(Err(error)) => {
                        controller.log.warn("account check failed", Some(&error));
                        controller.profile_error = Some(crate::feed::error_text(&error));
                    }
                    None => controller.profile_error = Some(ym_i18n::t(ym_i18n::Str::ErrorNetwork).to_owned()),
                }
                controller.profile_ready = true;
                cx.notify();
                cx.emit(AccountChanged);
            })
            .ok();
        })
        .detach();
    }

    /// Both a new login and a retry must bypass stale session and account caches.
    pub fn on_login_complete(&mut self, cx: &mut Context<Self>) {
        self.begin_change(cx);
        self.probe(true, cx);
    }

    fn begin_change(&mut self, cx: &mut Context<Self>) {
        self.revision += 1;
        self.profile_ready = false;
        self.profile_error = None;
        self.signed_in = false;
        self.account = None;
        cx.notify();
    }

    /// Keep personalized feeds closed until logout has completed.
    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.begin_change(cx);
        let revision = self.revision;
        let (engines, log) = (cx.global::<AppGraph>().engines.clone(), self.log.clone());
        let done = on_core(cx, async move { crate::signin::sign_out(engines, &log).await });
        cx.spawn(async move |this, cx| {
            let result = done.await;
            this.update(cx, |controller, cx| {
                if controller.revision != revision {
                    return;
                }
                controller.profile_error = match result {
                    Some(Ok(())) => None,
                    Some(Err(error)) => Some(crate::feed::error_text(&error)),
                    None => Some(ym_i18n::t(ym_i18n::Str::ErrorNetwork).to_owned()),
                };
                controller.profile_ready = true;
                cx.notify();
                cx.emit(AccountChanged);
            })
            .ok();
        })
        .detach();
    }
}
