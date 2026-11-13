//! Signup vetting for account creation: disposable-address providers are
//! refused, and signups are throttled per client IP and per email domain.

use crate::config::AbusePolicy;
use crate::error::{CoreError, Result};
use crate::store::PgStore;

/// Free-mail providers: many unrelated people share them, so the per-domain
/// throttle does not apply (the per-IP one still does).
pub const FREEMAIL_DOMAINS: &[&str] = &[
    "gmail.com",
    "googlemail.com",
    "outlook.com",
    "hotmail.com",
    "live.com",
    "msn.com",
    "yahoo.com",
    "yahoo.co.uk",
    "ymail.com",
    "icloud.com",
    "me.com",
    "mac.com",
    "proton.me",
    "protonmail.com",
    "pm.me",
    "aol.com",
    "gmx.com",
    "gmx.de",
    "gmx.net",
    "web.de",
    "mail.com",
    "zoho.com",
    "fastmail.com",
    "hey.com",
    "yandex.com",
    "yandex.ru",
    "mail.ru",
    "qq.com",
    "163.com",
    "126.com",
    "naver.com",
    "tutanota.com",
    "tuta.io",
    "hushmail.com",
];

/// Disposable / throwaway providers (built-in list; extend with
/// `DISPOSABLE_DOMAINS_FILE`).
pub const DISPOSABLE_DOMAINS: &[&str] = &[
    "mailinator.com",
    "mailinator2.com",
    "notmailinator.com",
    "guerrillamail.com",
    "guerrillamail.net",
    "guerrillamail.org",
    "guerrillamail.biz",
    "guerrillamail.de",
    "guerrillamailblock.com",
    "grr.la",
    "sharklasers.com",
    "spam4.me",
    "10minutemail.com",
    "10minutemail.net",
    "10minemail.com",
    "10mail.org",
    "tempmail.com",
    "temp-mail.org",
    "temp-mail.io",
    "tempmail.dev",
    "tempmail.plus",
    "tempmail.ninja",
    "tempmailo.com",
    "tempmail.net",
    "tmpmail.net",
    "tmpmail.org",
    "tempail.com",
    "tempr.email",
    "tempinbox.com",
    "tempsky.com",
    "tempemail.net",
    "temporary-mail.net",
    "yopmail.com",
    "yopmail.fr",
    "yopmail.net",
    "cool.fr.nf",
    "jetable.fr.nf",
    "nospam.ze.tc",
    "nomail.xl.cx",
    "mega.zik.dj",
    "speed.1s.fr",
    "courriel.fr.nf",
    "moncourrier.fr.nf",
    "monemail.fr.nf",
    "monmail.fr.nf",
    "hide.biz.st",
    "mymail.infos.st",
    "trashmail.com",
    "trashmail.de",
    "trashmail.net",
    "trashmail.me",
    "trash-mail.com",
    "trashinbox.com",
    "kurzepost.de",
    "wegwerfmail.de",
    "wegwerfmail.net",
    "getnada.com",
    "nada.email",
    "dispostable.com",
    "maildrop.cc",
    "mailsac.com",
    "mailnesia.com",
    "mailcatch.com",
    "mailtemp.net",
    "mailtemp.org",
    "mail-temp.com",
    "mailpoof.com",
    "mailforspam.com",
    "mailmetrash.com",
    "mailnull.com",
    "mailexpire.com",
    "mailslite.com",
    "mailzilla.com",
    "mailshell.com",
    "mailin8r.com",
    "mailtothis.com",
    "mailinater.com",
    "throwawaymail.com",
    "throwam.com",
    "fakeinbox.com",
    "fakemail.net",
    "emailfake.com",
    "emailondeck.com",
    "emltmp.com",
    "mohmal.com",
    "mintemail.com",
    "mytemp.email",
    "discard.email",
    "discardmail.com",
    "spamgourmet.com",
    "spamgourmet.net",
    "spamgourmet.org",
    "burnermail.io",
    "inboxkitten.com",
    "moakt.com",
    "moakt.cc",
    "1secmail.com",
    "1secmail.org",
    "1secmail.net",
    "wwjmp.com",
    "esiix.com",
    "xojxe.com",
    "yoggm.com",
    "dcctb.com",
    "kzccv.com",
    "qiott.com",
    "vjuum.com",
    "laafd.com",
    "txcct.com",
    "33mail.com",
    "anonbox.net",
    "luxusmail.org",
    "nwytg.net",
    "generator.email",
    "crazymailing.com",
    "mail.tm",
    "harakirimail.com",
    "cs.email",
    "spamex.com",
    "jetable.org",
    "trbvm.com",
    "spambog.com",
    "spambog.de",
    "spambog.ru",
    "dropmail.me",
    "getairmail.com",
    "spamfree24.org",
    "dodgit.com",
    "filzmail.com",
    "incognitomail.org",
    "deadaddress.com",
    "spambox.us",
    "e4ward.com",
    "binkmail.com",
    "bobmail.info",
    "chammy.info",
    "devnullmail.com",
    "letthemeatspam.com",
    "reallymymail.com",
    "reconmail.com",
    "safetymail.info",
    "sogetthis.com",
    "spamherelots.com",
    "spamhereplease.com",
    "suremail.info",
    "thisisnotmyrealemail.com",
    "tradermail.info",
    "veryrealemail.com",
    "zippymail.info",
    "streetwisemail.com",
    "mailtemporaire.fr",
    "objectmail.com",
    "proxymail.eu",
    "rcpt.at",
    "mailcker.com",
    "mail-temporaire.fr",
    "mailscrap.com",
    "owlpic.com",
    "pokemail.net",
    "spamspot.com",
    "tempomail.fr",
    "trash2009.com",
    "mailnator.com",
    "spamavert.com",
    "spamcero.com",
    "spamcorptastic.com",
    "spamday.com",
    "spamfree.eu",
    "spaml.com",
    "spamobox.com",
    "spamoff.de",
    "spamslicer.com",
    "spamthisplease.com",
    "spamtrail.com",
    "tempe-mail.com",
    "tempemail.co.za",
    "tempymail.com",
    "thankyou2010.com",
    "trash-amil.com",
    "trashdevil.com",
    "trashemail.de",
    "trashymail.com",
    "trashymail.net",
    "trillianpro.com",
    "turual.com",
    "twinmail.de",
    "tyldd.com",
    "uggsrock.com",
    "upliftnow.com",
    "uplipht.com",
    "venompen.com",
    "veryrealemail.com",
    "viditag.com",
    "viewcastmedia.com",
    "viewcastmedia.net",
    "viewcastmedia.org",
    "webm4il.info",
    "wh4f.org",
    "whyspam.me",
    "willselfdestruct.com",
    "winemaven.info",
    "wronghead.com",
    "wuzup.net",
    "wuzupmail.net",
    "xagloo.com",
    "xemaps.com",
    "xents.com",
    "xmaily.com",
    "xoxy.net",
    "yep.it",
    "yogamaven.com",
    "yuurok.com",
    "zehnminutenmail.de",
    "zippymail.info",
    "zoemail.net",
    "zomg.info",
];

fn domain_of(email: &str) -> String {
    email
        .trim()
        .rsplit_once('@')
        .map(|(_, d)| d.trim_end_matches('.').to_ascii_lowercase())
        .unwrap_or_default()
}

/// `domain` or a parent of it is on `list`.
fn on_list(domain: &str, list: &[&str]) -> bool {
    list.iter()
        .any(|d| domain == *d || domain.ends_with(&format!(".{d}")))
}

pub fn is_disposable(email: &str, extra: &[String]) -> bool {
    let domain = domain_of(email);
    on_list(&domain, DISPOSABLE_DOMAINS) || extra.contains(&domain)
}

pub fn is_freemail(email: &str) -> bool {
    on_list(&domain_of(email), FREEMAIL_DOMAINS)
}

/// Refuse disposable addresses and apply the signup throttles. `ip` is the
/// client address (or `"unknown"`).
pub async fn vet(
    store: &PgStore,
    policy: &AbusePolicy,
    email: &str,
    ip: &str,
    extra_disposable: &[String],
) -> Result<()> {
    if is_disposable(email, extra_disposable) {
        return Err(CoreError::DisposableEmail(
            "Disposable email addresses cannot open an account. Use your work or personal address."
                .into(),
        ));
    }
    if ip != "unknown"
        && !store
            .throttle_hit(
                &format!("signup:ip:{ip}"),
                3600,
                policy.signup_per_ip_per_hour,
            )
            .await?
    {
        return Err(CoreError::Throttled(
            "Too many accounts were created from this network recently. Try again in an hour."
                .into(),
        ));
    }
    let domain = domain_of(email);
    if !is_freemail(email)
        && !store
            .throttle_hit(
                &format!("signup:domain:{domain}"),
                86_400,
                policy.signup_per_domain_per_day,
            )
            .await?
    {
        return Err(CoreError::Throttled(format!(
            "Too many accounts were created for `{domain}` today. Invite teammates into the existing account instead."
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists() {
        assert!(is_disposable("x@mailinator.com", &[]));
        assert!(is_disposable("x@sub.yopmail.com", &[]));
        assert!(is_disposable("x@custom.test", &["custom.test".into()]));
        assert!(!is_disposable("x@acme.io", &[]));
        assert!(is_freemail("x@gmail.com"));
    }
}
