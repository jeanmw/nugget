//! Cross-call context: carry facts learned in prior calls with the same
//! company into the next call's coach prompts.
//!
//! The company key is `sessions.counterpart_domain` — usually an email
//! domain derived from calendar attendees (the founder's own domain and
//! freemail providers are never used as a key), or whatever the user typed
//! into the pre-call "Company" field, normalized. The carried content is
//! each prior call's audit `callSummary` (facts about the counterpart —
//! headline / key takeaways / next steps), which every audit shape emits
//! under the same JSON key, so extraction is shape-agnostic.

use serde::Serialize;

use crate::store::CompanyCallRow;

/// Domains that identify a mail provider, not a company. Deriving a company
/// key from one of these would link unrelated people who happen to share a
/// provider, so they take the person-level (full address) key path instead.
///
/// Two-part check: this exact list (single-domain providers + major ISP
/// mailboxes), plus `FREEMAIL_BRANDS`, which matches the leading label so
/// the big providers' country domains (outlook.de, hotmail.fr, yahoo.co.jp,
/// live.co.uk…) are covered without enumerating every TLD.
const FREEMAIL_DOMAINS: &[&str] = &[
    "msn.com",
    "me.com",
    "mac.com",
    "pm.me",
    "hey.com",
    "fastmail.com",
    "fastmail.fm",
    "mail.com",
    "mail.ru",
    "email.com",
    "zoho.com",
    "tutanota.com",
    "tuta.io",
    "hushmail.com",
    "qq.com",
    "163.com",
    "126.com",
    "naver.com",
    "daum.net",
    "rediffmail.com",
    "web.de",
    "t-online.de",
    "freenet.de",
    "orange.fr",
    "wanadoo.fr",
    "free.fr",
    "sfr.fr",
    "laposte.net",
    "libero.it",
    "seznam.cz",
    "wp.pl",
    "comcast.net",
    "verizon.net",
    "att.net",
    "sbcglobal.net",
    "cox.net",
    "charter.net",
    "earthlink.net",
    "btinternet.com",
    "sky.com",
    "talktalk.net",
    "virginmedia.com",
    "shaw.ca",
    "rogers.com",
    "sympatico.ca",
    "bigpond.com",
    "optusnet.com.au",
    "xtra.co.nz",
];

/// Mail-provider brands matched on a domain's LEADING label, so every
/// country/TLD variant of the majors is caught (gmail.com, outlook.fr,
/// hotmail.co.uk, yahoo.co.jp, live.de, yandex.ru…). These are famous
/// mail brands — a real company whose own email domain leads with one of
/// these labels effectively doesn't exist, and the failure mode is mild
/// anyway (person-level keys still thread repeat calls correctly).
const FREEMAIL_BRANDS: &[&str] = &[
    "gmail",
    "googlemail",
    "outlook",
    "hotmail",
    "live",
    "yahoo",
    "ymail",
    "rocketmail",
    "icloud",
    "aol",
    "proton",
    "protonmail",
    "gmx",
    "yandex",
];

/// How many prior calls feed the prompt block. More history means more
/// cached-prefix tokens on every session; three recent calls carry the
/// thread without bloating it.
pub const MAX_PRIOR_CALLS: usize = 3;

fn is_freemail(domain: &str) -> bool {
    if FREEMAIL_DOMAINS.contains(&domain) {
        return true;
    }
    domain
        .split_once('.')
        .is_some_and(|(brand, _)| FREEMAIL_BRANDS.contains(&brand))
}

/// Normalize a user-typed company field (or an email/URL pasted into it)
/// into a stable match key. Accepts a bare domain, a URL, an email address,
/// or a plain company name; everything lowercases and trims so "Acme " and
/// "acme" collide the way users expect.
///
/// One deliberate exception: a pasted email on a FREEMAIL provider keeps
/// the full address as the key. "jane@acme.com" → "acme.com" (the company
/// is the identity), but "jane@gmail.com" must never collapse to
/// "gmail.com" — the person is the identity there, and the derived-from-
/// calendar path produces the same full-address key for freemail
/// counterparts, so repeat calls with the same person still link.
pub fn normalize_company_key(raw: &str) -> Option<String> {
    let mut s = raw.trim().to_lowercase();
    if s.is_empty() {
        return None;
    }
    if let Some(at) = s.rfind('@') {
        let domain = s[at + 1..].trim().to_string();
        if is_freemail(&domain) {
            let full: String = s.split_whitespace().collect();
            return Some(full);
        }
        s = domain;
    }
    for prefix in ["https://", "http://"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.to_string();
        }
    }
    if let Some(rest) = s.strip_prefix("www.") {
        s = rest.to_string();
    }
    if let Some(slash) = s.find('/') {
        s.truncate(slash);
    }
    let s = s.trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn email_domain(email: &str) -> Option<&str> {
    let domain = email.trim().rsplit('@').next()?;
    if domain.is_empty() || domain == email.trim() || !domain.contains('.') {
        return None;
    }
    Some(domain)
}

/// Everything the founder is, for exclusion purposes. Grew from a single
/// connected-account email because a founder routinely has more than one
/// identity: a work address on the calendar and a personal freemail address
/// that lands on invites. Without the full set, their OWN address becomes
/// the counterpart key and their calls start threading to each other
/// (dogfood 2026-08-07 — see `docs/DECISIONS.md`).
#[derive(Default)]
pub struct SelfIdentity<'a> {
    /// The connected Google account, when Calendar is linked.
    pub email: Option<&'a str>,
    /// `settings.founder.website`, normalized to a domain.
    pub site: Option<&'a str>,
    /// `settings.founder.other_emails` — addresses the founder declared as
    /// also theirs.
    pub other_emails: &'a [String],
}

/// How much the derivation trusts its own answer. This exists because a
/// WRONG key is worse than NO key: it silently threads unrelated calls
/// together and feeds the coach facts about the wrong people, with nothing
/// on screen to say so. Same abstain-bias as the live selector's custom-mode
/// matcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyConfidence {
    /// An external company domain among the attendees. Strong: a domain that
    /// is neither freemail nor the founder's own is a real organization.
    Company,
    /// A single freemail ADDRESS, with no company domain to prefer. Weak: one
    /// gmail address on an invite could be the counterpart, a colleague, or
    /// the founder's own second identity. Never auto-persisted — suggested
    /// for confirmation only.
    Person,
}

#[derive(Debug, Clone)]
pub struct DerivedCounterpart {
    pub key: String,
    pub confidence: KeyConfidence,
}

impl DerivedCounterpart {
    /// Whether this may be written to `sessions.counterpart_domain` without
    /// the founder confirming it.
    pub fn auto_persistable(&self) -> bool {
        self.confidence == KeyConfidence::Company
    }
}

/// Pick the counterpart's match key from calendar attendee emails.
///
/// Two tiers. First choice is a COMPANY domain: exclude the founder's own
/// domain (from the connected Google account — an all-internal meeting
/// derives nothing, and teammates on an external call's invite never
/// become the key), freemail providers, and room resources; among the
/// rest the most frequent domain wins (first-seen breaks ties), since the
/// counterpart side usually outnumbers any stray third party.
///
/// When no company domain remains — the counterpart is on gmail/outlook/
/// etc. — fall back to the full freemail ADDRESS as a person-level key
/// (excluding the founder's own address). "gmail.com" would link
/// strangers, but "jane@gmail.com" is one person, so repeat calls with
/// the same freemail counterpart still thread together.
///
/// `self_site` is the founder's own site from settings, normalized to a
/// domain. It exists because `self_email` comes from the CONNECTED Google
/// account — a founder who never linked Calendar had no self-domain at all,
/// so an internal meeting keyed cross-call memory to their own company.
/// Either source excludes; a freemail site entry is ignored (it would
/// exclude every freemail counterpart, not just the founder).
pub fn derive_counterpart_domain(
    attendee_emails: &[String],
    identity: &SelfIdentity<'_>,
) -> Option<DerivedCounterpart> {
    let self_email_norm = identity.email.map(|e| e.trim().to_lowercase());
    let self_domain = identity
        .email
        .and_then(email_domain)
        .map(|d| d.to_lowercase());
    let self_site_domain = identity
        .site
        .and_then(normalize_company_key)
        .filter(|d| !is_freemail(d));
    let self_others: Vec<String> = identity
        .other_emails
        .iter()
        .map(|e| e.trim().to_lowercase())
        .filter(|e| !e.is_empty())
        .collect();

    let mut company_counts: Vec<(String, usize)> = Vec::new();
    let mut freemail_counts: Vec<(String, usize)> = Vec::new();
    let mut bump = |counts: &mut Vec<(String, usize)>, key: String| {
        match counts.iter_mut().find(|(k, _)| *k == key) {
            Some((_, n)) => *n += 1,
            None => counts.push((key, 1)),
        }
    };
    for email in attendee_emails {
        let Some(domain) = email_domain(email) else {
            continue;
        };
        let domain = domain.to_lowercase();
        let address = email.trim().to_lowercase();
        if Some(&address) == self_email_norm.as_ref() || self_others.contains(&address) {
            continue;
        }
        if domain.ends_with(".calendar.google.com") {
            continue;
        }
        if is_freemail(&domain) {
            // A freemail founder shares a "domain" with every other
            // freemail user — only their own addresses (above) are theirs,
            // so other gmail/outlook attendees still count.
            bump(&mut freemail_counts, address);
            continue;
        }
        // A non-freemail domain that also appears in the founder's declared
        // identities is theirs — covers a second work address on a domain
        // the connected account doesn't share.
        if Some(&domain) == self_domain.as_ref()
            || Some(&domain) == self_site_domain.as_ref()
            || self_others
                .iter()
                .filter_map(|e| email_domain(e))
                .any(|d| d == domain)
        {
            continue;
        }
        bump(&mut company_counts, domain);
    }
    let pick = |counts: Vec<(String, usize)>| {
        counts.into_iter().max_by_key(|(_, n)| *n).map(|(k, _)| k)
    };
    if let Some(key) = pick(company_counts) {
        return Some(DerivedCounterpart {
            key,
            confidence: KeyConfidence::Company,
        });
    }
    pick(freemail_counts).map(|key| DerivedCounterpart {
        key,
        confidence: KeyConfidence::Person,
    })
}

/// The content-facts slice of a stored audit (`callSummary`), extracted
/// shape-agnostically from the raw JSON. Serialized to the frontend for
/// the upcoming-call prep blurb.
#[derive(Debug, Clone, Serialize)]
pub struct PriorCallSummary {
    #[serde(rename = "sessionId")]
    pub session_id: String,
    pub title: String,
    #[serde(rename = "startedAt")]
    pub started_at: String,
    pub headline: Option<String>,
    #[serde(rename = "keyTakeaways")]
    pub key_takeaways: Vec<String>,
    #[serde(rename = "nextSteps")]
    pub next_steps: Vec<String>,
}

/// Extract the `callSummary` content block from any stored audit shape.
/// Every audit variant (discovery/sales/fundraising/custom/flex) emits
/// `callSummary: {headline, keyTakeaways, nextSteps}` under the same key;
/// a missing or malformed block yields `None` fields rather than an error.
pub fn extract_prior_call_summary(row: &CompanyCallRow) -> PriorCallSummary {
    let mut out = PriorCallSummary {
        session_id: row.session_id.clone(),
        title: row.title.clone(),
        started_at: row.started_at.clone(),
        headline: None,
        key_takeaways: Vec::new(),
        next_steps: Vec::new(),
    };
    let Some(raw) = row.audit_json.as_deref() else {
        return out;
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(raw) else {
        return out;
    };
    let Some(cs) = v.get("callSummary") else {
        return out;
    };
    out.headline = cs
        .get("headline")
        .and_then(|h| h.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let str_items = |key: &str| -> Vec<String> {
        cs.get(key)
            .and_then(|k| k.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|i| i.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    out.key_takeaways = str_items("keyTakeaways");
    out.next_steps = str_items("nextSteps");
    out
}

/// Render prior-call summaries into the prompt block appended by
/// `compose_system_prompt`. Returns `None` when no prior call carries any
/// usable content (a session with no audit contributes nothing). The block
/// is session-stable, so it rides the cached system prefix like the founder
/// and session context blocks.
pub fn build_cross_call_context(summaries: &[PriorCallSummary]) -> Option<String> {
    let mut body = String::new();
    for s in summaries.iter().take(MAX_PRIOR_CALLS) {
        if s.headline.is_none() && s.key_takeaways.is_empty() && s.next_steps.is_empty() {
            continue;
        }
        let date = s.started_at.split('T').next().unwrap_or(&s.started_at);
        body.push_str(&format!("### {} — {}\n", date, s.title));
        if let Some(h) = &s.headline {
            body.push_str(h);
            body.push('\n');
        }
        if !s.key_takeaways.is_empty() {
            body.push_str("What was learned:\n");
            for t in &s.key_takeaways {
                body.push_str("- ");
                body.push_str(t);
                body.push('\n');
            }
        }
        if !s.next_steps.is_empty() {
            body.push_str("Agreed next steps at the time:\n");
            for t in &s.next_steps {
                body.push_str("- ");
                body.push_str(t);
                body.push('\n');
            }
        }
        body.push('\n');
    }
    let body = body.trim_end();
    if body.is_empty() {
        None
    } else {
        Some(body.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ident<'a>(email: Option<&'a str>) -> SelfIdentity<'a> {
        SelfIdentity { email, site: None, other_emails: &[] }
    }

    /// Existing assertions care about the KEY, not the confidence tier.
    fn key(d: Option<DerivedCounterpart>) -> Option<String> {
        d.map(|d| d.key)
    }


    fn row(audit_json: Option<&str>) -> CompanyCallRow {
        CompanyCallRow {
            session_id: "s1".into(),
            title: "Acme intro".into(),
            started_at: "2026-08-01T15:00:00Z".into(),
            audit_json: audit_json.map(str::to_string),
        }
    }

    #[test]
    fn normalize_handles_domains_urls_emails_and_names() {
        assert_eq!(
            normalize_company_key("  Acme.com "),
            Some("acme.com".into())
        );
        assert_eq!(
            normalize_company_key("https://www.Acme.com/about"),
            Some("acme.com".into())
        );
        assert_eq!(
            normalize_company_key("jane@acme.com"),
            Some("acme.com".into())
        );
        assert_eq!(normalize_company_key("Acme Corp"), Some("acme corp".into()));
        assert_eq!(normalize_company_key("   "), None);
    }

    #[test]
    fn normalize_keeps_full_address_for_freemail() {
        // "gmail.com" as a key would link strangers; the person IS the key.
        assert_eq!(
            normalize_company_key(" Jane.Doe@Gmail.com "),
            Some("jane.doe@gmail.com".into())
        );
        // Company email still collapses to the company.
        assert_eq!(
            normalize_company_key("jane@acme.com"),
            Some("acme.com".into())
        );
    }

    #[test]
    fn derive_excludes_self_and_freemail_and_picks_majority() {
        let emails = vec![
            "me@founder.co".to_string(),
            "jane@acme.com".to_string(),
            "bob@acme.com".to_string(),
            "advisor@gmail.com".to_string(),
            "vc@fund.vc".to_string(),
        ];
        // A company domain always beats the freemail person-key fallback.
        assert_eq!(
            key(derive_counterpart_domain(&emails, &ident(Some("me@founder.co")))),
            Some("acme.com".into())
        );
    }

    #[test]
    fn derive_returns_none_for_internal_only_calls() {
        let emails = vec![
            "me@founder.co".to_string(),
            "teammate@founder.co".to_string(),
            "boss@founder.co".to_string(),
        ];
        assert_eq!(key(derive_counterpart_domain(&emails, &ident(Some("me@founder.co")))), None);
    }

    // The settings website field exists for this: without a connected Google
    // account there is no self_email, so before it, an internal-only meeting
    // keyed cross-call memory to the founder's OWN company.
    #[test]
    fn derive_excludes_the_founders_own_site_without_a_connected_account() {
        let emails = vec![
            "me@founder.co".to_string(),
            "teammate@founder.co".to_string(),
        ];
        assert_eq!(key(derive_counterpart_domain(&emails, &ident(None))), Some("founder.co".into()));
        // URL form, trailing path and www all normalize to the bare domain.
        assert_eq!(
            key(derive_counterpart_domain(&emails, &SelfIdentity { email: None, site: Some("https://www.founder.co/about"), other_emails: &[] })),
            None
        );
        // A real counterpart still keys through the founder's own site.
        let mixed = vec!["me@founder.co".to_string(), "buyer@acme.com".to_string()];
        assert_eq!(
            key(derive_counterpart_domain(&mixed, &SelfIdentity { email: None, site: Some("founder.co"), other_emails: &[] })),
            Some("acme.com".into())
        );
        // A freemail site entry must NOT exclude freemail counterparts.
        let freemail = vec!["them@gmail.com".to_string()];
        assert_eq!(
            key(derive_counterpart_domain(&freemail, &SelfIdentity { email: None, site: Some("gmail.com"), other_emails: &[] })),
            Some("them@gmail.com".into())
        );
    }

    // The dogfood bug, verbatim: Calendar connected as the work address, the
    // founder's PERSONAL address on the invite. Nothing knew the second one
    // was also them, so their own address became the counterpart and their
    // calls started threading to each other.
    #[test]
    fn a_founders_second_identity_is_never_the_counterpart() {
        let emails = vec![
            "jean@nugget.rocks".to_string(),
            "founder.personal@gmail.com".to_string(),
        ];
        let work_only = SelfIdentity {
            email: Some("jean@nugget.rocks"),
            site: None,
            other_emails: &[],
        };
        // Before: their own gmail is picked, and it is only WEAK evidence.
        let leaked = derive_counterpart_domain(&emails, &work_only).expect("derives");
        assert_eq!(leaked.key, "founder.personal@gmail.com");
        assert!(!leaked.auto_persistable(), "a lone freemail address must not auto-key");

        // After: declared as also-them, nothing is derived at all.
        let others = vec!["founder.personal@gmail.com".to_string()];
        let full = SelfIdentity {
            email: Some("jean@nugget.rocks"),
            site: None,
            other_emails: &others,
        };
        assert!(derive_counterpart_domain(&emails, &full).is_none());
    }

    #[test]
    fn a_declared_other_address_also_excludes_its_company_domain() {
        // A second WORK address on a domain the connected account doesn't
        // share — teammates on it must not become the counterpart either.
        let emails = vec!["me@other-co.com".to_string(), "colleague@other-co.com".to_string()];
        let others = vec!["me@other-co.com".to_string()];
        let id = SelfIdentity { email: Some("jean@nugget.rocks"), site: None, other_emails: &others };
        assert!(derive_counterpart_domain(&emails, &id).is_none());
    }

    #[test]
    fn a_real_company_domain_still_auto_keys() {
        // Abstain-bias must not cost us the common case: an external company
        // domain is strong evidence and keys without confirmation.
        let emails = vec!["me@founder.co".to_string(), "buyer@acme.com".to_string()];
        let d = derive_counterpart_domain(&emails, &ident(Some("me@founder.co"))).expect("derives");
        assert_eq!(d.key, "acme.com");
        assert_eq!(d.confidence, KeyConfidence::Company);
        assert!(d.auto_persistable());
    }

    #[test]
    fn derive_falls_back_to_freemail_address_as_person_key() {
        // Counterpart on gmail: the full address keys the thread, so
        // repeat calls with the same person link across sessions.
        let emails = vec!["me@founder.co".to_string(), "Them@Gmail.com".to_string()];
        assert_eq!(
            key(derive_counterpart_domain(&emails, &ident(Some("me@founder.co")))),
            Some("them@gmail.com".into())
        );
    }

    #[test]
    fn freemail_covers_country_variants_and_isp_mailboxes() {
        // Brand-label matching: the majors' country domains are freemail
        // without enumerating every TLD.
        for d in [
            "outlook.de",
            "hotmail.fr",
            "hotmail.co.uk",
            "yahoo.co.jp",
            "live.co.uk",
            "yandex.ru",
            "gmx.at",
            "proton.me",
        ] {
            assert!(is_freemail(d), "{d} should be freemail");
        }
        // ISP mailboxes from the exact list.
        for d in ["comcast.net", "t-online.de", "orange.fr", "btinternet.com"] {
            assert!(is_freemail(d), "{d} should be freemail");
        }
        // Real company domains stay company domains.
        for d in ["acme.com", "founder.co", "liverpool.ac.uk", "gmailish.com"] {
            assert!(!is_freemail(d), "{d} should NOT be freemail");
        }

        // End to end: an outlook.fr counterpart keys by person.
        let emails = vec!["me@founder.co".to_string(), "Marc@Outlook.fr".to_string()];
        assert_eq!(
            key(derive_counterpart_domain(&emails, &ident(Some("me@founder.co")))),
            Some("marc@outlook.fr".into())
        );
    }

    #[test]
    fn derive_handles_a_freemail_founder() {
        // Founder's own account is gmail too: only their exact address is
        // excluded, not every gmail attendee.
        let emails = vec![
            "me.founder@gmail.com".to_string(),
            "them@gmail.com".to_string(),
        ];
        assert_eq!(
            key(derive_counterpart_domain(&emails, &ident(Some("Me.Founder@gmail.com")))),
            Some("them@gmail.com".into())
        );
        // And a real company domain on the invite still wins.
        let emails = vec![
            "me.founder@gmail.com".to_string(),
            "jane@acme.com".to_string(),
            "them@gmail.com".to_string(),
        ];
        assert_eq!(
            key(derive_counterpart_domain(&emails, &ident(Some("me.founder@gmail.com")))),
            Some("acme.com".into())
        );
    }

    #[test]
    fn extract_reads_call_summary_from_any_shape() {
        let raw = r#"{"callSummary":{"headline":"They churn on onboarding.","keyTakeaways":["Lost 3 customers in June"],"nextSteps":["Send pricing"]},"scorecard":{}}"#;
        let s = extract_prior_call_summary(&row(Some(raw)));
        assert_eq!(s.headline.as_deref(), Some("They churn on onboarding."));
        assert_eq!(s.key_takeaways, vec!["Lost 3 customers in June"]);
        assert_eq!(s.next_steps, vec!["Send pricing"]);
    }

    #[test]
    fn extract_survives_missing_or_malformed_audits() {
        assert!(extract_prior_call_summary(&row(None)).headline.is_none());
        assert!(extract_prior_call_summary(&row(Some("not json")))
            .headline
            .is_none());
        assert!(
            extract_prior_call_summary(&row(Some(r#"{"headline":"x"}"#)))
                .headline
                .is_none()
        );
    }

    #[test]
    fn build_skips_empty_summaries_and_formats_dates() {
        let empty = extract_prior_call_summary(&row(None));
        assert_eq!(build_cross_call_context(&[empty.clone()]), None);

        let raw = r#"{"callSummary":{"headline":"H.","keyTakeaways":["T"],"nextSteps":[]}}"#;
        let full = extract_prior_call_summary(&row(Some(raw)));
        let block = build_cross_call_context(&[empty, full]).expect("block");
        assert!(block.contains("### 2026-08-01 — Acme intro"));
        assert!(block.contains("H."));
        assert!(block.contains("- T"));
        assert!(!block.contains("Agreed next steps"));
    }
}
