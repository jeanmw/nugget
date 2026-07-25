//! Deterministic call-phase + secured-commitment signals (Phase 1 items
//! 4 & 6).
//!
//! Two review noise classes are checkable from lexical cues alone:
//! phase/call-type blindness (~12% — demos coached as interviews,
//! wind-downs coached mid-flight) and known-answer re-asks (the "7
//! booking cards after the debrief was locked" class). This module owns
//! the pure detectors; the coach loop, replay driver and guidance
//! forwarder consume them each tick. Everything is keyed to TRANSCRIPT
//! time so file replays behave identically to live sessions.
//!
//! Precision-first lexicons: a false BOOKED match suppresses the single
//! best nudge family (commitment conversion), so the booked list is
//! deliberately narrow — false negatives just mean the guard doesn't
//! engage. Demo cues are screen/deck/demo-explicit only ("let me show
//! you" is exactly the drift the pitching rule should catch, so it is
//! NOT a demo cue).

use crate::transcribe::Utterance;

/// What segment of the call the conversation is in right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallPhase {
    Normal,
    /// A screen-share / demo segment is (recently) in progress.
    Demo,
    /// The call is wrapping up.
    WindDown,
}

/// Wind-down stays hot this long after the newest wrap cue. Calls end
/// 20–40s after a closing cue in the corpus; the slack covers the "one
/// last thing" pattern without letting a mid-call false cue mask minutes
/// of real conversation.
const WINDDOWN_WINDOW_SECS: f64 = 150.0;
/// Demo stays hot this long after the newest demo cue; a live demo keeps
/// re-arming it ("can you see my screen", "on this next screen…").
const DEMO_WINDOW_SECS: f64 = 240.0;

/// High-precision subset of the wrap cues. general.rs's broad
/// `WRAP_CUE_PATTERNS` is fine as an extraction TRIGGER (a false positive
/// there costs one early state pass), but here a false wind-down masks
/// content rules for 150s — so mid-call-plausible phrases ("another
/// meeting", "running late", "one last thing") are deliberately absent.
/// These STRONG cues arm alone; the softer closing register lives in
/// `WEAK_WRAP_GROUPS` below and needs two-cue confirmation.
const PHASE_WRAP_CUES: &[&str] = &[
    "wrap up",
    "wrapping up",
    "let you go",
    "hard stop",
    "gotta run",
    "got to run",
    "have to run",
    "have to go",
    "got to go",
    "gotta go",
    "need to go",
    "have to jump",
    "need to jump",
    "out of time",
    "thanks for your time",
    "thank you for your time",
    // "appreciate your time" is deliberately WEAK (see WEAK_WRAP_GROUPS),
    // not strong: "I know you're busy, so I really appreciate your time"
    // is a common call-OPENING pleasantry, and a false strong cue masks
    // 150s unrevocably. "before I go, …" is absent for the same reason
    // ("before I go into the details" is routine presentation language).
    "before we go",
    "i should go",
    "let's wrap",
];

/// Weak wind-down cues — the "circle back" register real calls actually
/// close with. The 2026-07-22 dogfood calls' closings carried ZERO strong
/// cues until the literal final utterance ("we'll sync, and we can circle
/// back" / "circle back internally... we'll let you know" — 0/4 wind-downs
/// detected), so recall needs this register; but each phrase alone is
/// mid-call-plausible, so a weak cue only counts when a SECOND weak cue
/// from a DIFFERENT group lands within the pair window (same utterance
/// counts). Grouping exists because phrasings of one thought must not
/// confirm each other — measured on the corpus: the only mid-call weak
/// pair in ~40 sessions was "circle back" twice, 27s apart, which the
/// distinct-group rule correctly rejects while all four real closings
/// pair across groups.
const WEAK_WRAP_GROUPS: &[&[&str]] = &[
    &["circle back"],
    &[
        "we'll sync",
        "we will sync",
        "we can sync",
        "let's sync",
        "sync internally",
        // "We'll do a quick sync and get back to you" — the 2026-07-22
        // press-call closing the pair rule missed by three words.
        "quick sync",
        "a quick sync",
    ],
    &["we'll let you know", "we will let you know"],
    &["next steps"],
    &["get back to you"],
    &["be in touch"],
    // "we really appreciate your time, and we will be in touch soon" —
    // the 2026-07-23 fundraising close (pairs with "be in touch" in the
    // same utterance). Weak because the phrase also opens calls.
    &["appreciate your time"],
    &["great chatting", "great talking", "good chatting", "good talking"],
    // Weak, not strong: real closers in 3 corpus calls, but plausible as
    // reported speech about calls ("half our users just hop off after
    // the demo") — a 150s single-cue mask is too expensive for that.
    &["hop off"],
    &[
        "discuss internally",
        "review internally",
        "discuss with my team",
        "discuss with the team",
        "review it with my team",
        "take it back to the team",
        "take this back to the team",
    ],
];
const WEAK_WRAP_PAIR_WINDOW_SECS: f64 = 90.0;
/// A weak-pair confirmation is REVOKED once this much voiced speech (both
/// parties summed) lands after it — the conversation demonstrably kept
/// going, so the "closing" was a brush-off, not a wind-down. Calls end
/// 20–40s of wall-clock after a real closing cue in the corpus, so 45
/// VOICED seconds is comfortably past every real closing's tail chatter.
/// Strong cues are never revoked. The motivating miss (2026-07-23
/// discovery): the prospect's 3:38 brush-off "we can sync up and circle
/// back and get back to you" hit three distinct weak groups in one
/// utterance, confirmed a wind-down a quarter into the call, masked the
/// coach's best "Stop. Ask…" fires for 150s, and deferred the pacing
/// timer's origin past the entire ramble that followed — exactly the
/// moment discovery coaching should attack, silenced by it instead.
const WEAK_WRAP_REVOKE_VOICED_SECS: f64 = 45.0;

/// Screen-mechanics cues: the speaker is narrating the physical act of
/// sharing. Deferral SUFFIXES never apply to these — "I'll share my
/// screen and after that we'll look at pricing" is a demo starting, with
/// agenda talk after it, not a deferred demo.
const DEMO_MECHANIC_CUES: &[&str] = &[
    "share my screen",
    "sharing my screen",
    "see my screen",
    "screen share",
    "screenshare",
    "share your screen",
    "pull up the deck",
];
/// Demo-talk cues: the demo is being referred to as a thing, so deferral
/// suffixes ("do a demo later") make the mention inert.
const DEMO_TALK_CUES: &[&str] = &[
    "walk you through the deck",
    // "let me walk you through a slideshow" started a real demo the mask
    // missed (Pass-2.2: F-05 fired 30s into it). Narrow walk-you-through
    // variants only — bare "walk you through" is generic mid-call talk
    // ("walk me through the last time…" is a coaching phrase).
    "walk you through a deck",
    "walk you through a slideshow",
    "walk you through the slideshow",
    "walk you through the slides",
    "walk you through a demo",
    "walk you through the demo",
    "show you a demo",
    "give you a demo",
    "quick demo",
    "start the demo",
    "switch to the demo",
    "the demo real quick",
    "do a demo",
];

/// Talking ABOUT a demo is not a demo. The 2026-07-22 sales dogfood call
/// armed the mask at 0:29 on "I thought before we START THE DEMO," and the
/// resulting 240s window ate 11 valid S-02 fires — announcement/offer
/// context must leave a cue inert. A cue is an announcement when a
/// sequencing or offer marker sits immediately before it ("before we",
/// "I'd love to", "want me to") or a deferral marker immediately after it
/// ("later", "at the end"). Inert means inert: an announced cue neither
/// arms nor refreshes the demo window — when the demo actually starts,
/// the narration itself cues it ("share my screen", "can you see my
/// screen"). A missed demo just means normal coaching continues; a false
/// arm silences the coach for 4 minutes, so the asymmetry favors inert.
const DEMO_ANNOUNCE_BEFORE: &[&str] = &[
    "before",
    "after",
    "until",
    "once we",
    "when we",
    "love to",
    "happy to",
    "want me to",
    "do you want",
    "would you like",
    "should i",
    // "Can I walk you through a demo?" is an OFFER, not a start — the
    // actual start narrates its own mechanics.
    "can i",
    "could i",
    "mind if i",
];
const DEMO_ANNOUNCE_AFTER: &[&str] = &[
    "later",
    "at the end",
    "after",
    "next week",
    "another time",
    "some other time",
    "at some point",
];
/// How close (in bytes) a marker must sit to the cue to read as its
/// context — "before we actually start the demo" counts, a "before" a
/// whole clause away does not. The suffix gap is near-adjacent because a
/// deferral must defer THE CUE ("do the demo after the walkthrough"),
/// not the next agenda item ("start the demo and after that we'll do
/// questions" — a real start).
const ANNOUNCE_GAP_BEFORE: usize = 20;
const ANNOUNCE_GAP_AFTER: usize = 2;

/// A marker only reads as the cue's context within the SAME sentence —
/// "Sure, happy to. Let me start the demo." is an accepted offer followed
/// by the demo actually starting, not an announcement. (Byte offsets from
/// `match_indices` are valid UTF-8 boundaries, so the slice is safe.)
fn no_sentence_break(lower: &str, from: usize, to: usize) -> bool {
    !lower[from..to].contains(['.', '?', '!'])
}

fn demo_cue_is_announced(lower: &str, cue_start: usize, cue_end: usize, deferable: bool) -> bool {
    let before = DEMO_ANNOUNCE_BEFORE.iter().any(|m| {
        lower.match_indices(m).any(|(p, _)| {
            let m_end = p + m.len();
            m_end <= cue_start
                && cue_start - m_end <= ANNOUNCE_GAP_BEFORE
                && no_sentence_break(lower, m_end, cue_start)
        })
    });
    before
        || (deferable
            && DEMO_ANNOUNCE_AFTER.iter().any(|m| {
                lower.match_indices(m).any(|(p, _)| {
                    p >= cue_end
                        && p - cue_end <= ANNOUNCE_GAP_AFTER
                        && no_sentence_break(lower, cue_end, p)
                })
            }))
}

/// Whether this utterance contains a demo cue in ARMING context (at least
/// one occurrence not announcement-marked).
fn demo_cue_arms(lower: &str) -> bool {
    let arming = |cues: &[&str], deferable: bool| {
        cues.iter().any(|c| {
            lower
                .match_indices(c)
                .any(|(s, m)| !demo_cue_is_announced(lower, s, s + m.len(), deferable))
        })
    };
    arming(DEMO_MECHANIC_CUES, false) || arming(DEMO_TALK_CUES, true)
}

/// A follow-up was concretely BOOKED — date/invite/calendar language.
/// Either speaker counts (the counterpart saying "I'll send the invite"
/// secures the step just as well).
const BOOKED_CUES: &[&str] = &[
    "calendar invite",
    "send you an invite",
    "send an invite",
    "send the invite",
    "send over an invite",
    "i'll send the invite",
    "put it on the calendar",
    "put some time on your calendar",
    "put it on our calendars",
    "booked a time",
    "booked a call",
    "booked a meeting",
    "scheduled a call",
    "scheduled a meeting",
    "scheduled a follow",
    "i'll schedule it",
    "we'll schedule it",
    "meeting is set",
];

/// A NEW soft commitment appeared — re-arms the conversion family after
/// something was already secured ("one per call unless a new soft
/// commitment appears", strategy §8.4).
// "i'll send"/"we'll send" are deliberately ABSENT: "I'll send you the
// recap" is routine post-booking chatter and would permanently re-arm
// (latch) the conversion family after every real booking.
const SOFT_COMMIT_CUES: &[&str] = &[
    "circle back",
    "keep me posted",
    "keep in touch",
    "stay in touch",
    // "we will be in touch soon" — the 2026-07-23 fundraising brush-off
    // that never armed the converter (only keep/stay variants matched).
    "be in touch",
    "get back to you",
    // "let me take this back to the team" — the Pass-2.2 sales soft
    // non-commit the converter slept through (twice in one close).
    "take this back to the team",
    "take it back to the team",
    "let's find time",
    "let's find a time",
    "touch base",
    "follow up with you",
    // The 2026-07-24 sales close: "…a follow-up conversation where we
    // scope out our use cases… towards the end of this month" agreed a
    // NEXT meeting with no date — the converter never armed and Aylon
    // flagged the missing Confirm-next-steps nudge. Deliberately narrow to
    // the "follow-up conversation" phrasing: bare "another meeting" /
    // "later meeting" / "next conversation" are unbounded substrings that
    // also match mid-call excusals ("I've got another meeting"), declines
    // ("no later meeting works") and agenda self-reference ("this is just
    // a follow-up") — a false arm nags the founder for a date that isn't
    // owed. "end of the month" is not a BOOKED day token, so the arm on a
    // real follow-up survives to prompt for a specific date.
    "follow-up conversation",
    "follow up conversation",
];

/// Day/time-agreement pattern: an explicit scheduling move plus a concrete
/// day in the SAME utterance reads as a booking ("we can set up a call
/// maybe next Tuesday at five" — the one real booking across the
/// 2026-07-22 dogfood calls, which the invite/calendar lexicon missed).
/// The verb list is deliberately narrow: corpus-measured false positives
/// killed "talk"/"meet" ("we'll talk to you tomorrow then", "Friday
/// afternoons I'm locked in..."), and bare "schedule"/"book" tokens hit
/// noun uses ("my schedule on Tuesday", "we're fully booked"). Day words
/// match on token boundaries so habitual plurals ("Mondays") don't count.
const BOOKED_SCHED_PHRASES: &[&str] = &[
    "set up a call",
    "set up a meeting",
    "set up some time",
    "set up time",
    "schedule a",
    "schedule it",
    "schedule something",
    "schedule time",
    "book a",
    "book us",
    "book it",
    "book time",
    "put time on",
    "put some time on",
    "grab time",
    "grab a slot",
];
const BOOKED_DAY_TOKENS: &[&str] = &[
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
    "tomorrow",
];
/// Habitual/routine markers: "we set up a call EVERY Monday" describes a
/// process, not a booking — and a false BOOKED silences the best family.
const BOOKED_HABITUAL_TOKENS: &[&str] =
    &["every", "each", "usually", "typically", "normally", "weekly", "biweekly"];

/// Phrase match on token boundaries: "book a" must not hit "facebook a".
fn contains_phrase_bounded(lower: &str, phrase: &str) -> bool {
    lower.match_indices(phrase).any(|(p, m)| {
        let before_ok = lower[..p]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let after_ok = lower[p + m.len()..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
        before_ok && after_ok
    })
}

fn day_time_agreement(lower: &str) -> bool {
    if !BOOKED_SCHED_PHRASES
        .iter()
        .any(|p| contains_phrase_bounded(lower, p))
    {
        return false;
    }
    let tokens = crate::coach::suppress::token_set(lower);
    if BOOKED_HABITUAL_TOKENS.iter().any(|h| tokens.contains(*h)) {
        return false;
    }
    BOOKED_DAY_TOKENS.iter().any(|d| tokens.contains(*d))
}

fn contains_any(lower: &str, cues: &[&str]) -> bool {
    cues.iter().any(|c| lower.contains(c))
}

/// Deterministic per-tick signals, scanned from the finalized transcript.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct DetSignals {
    /// Current phase; `None`-equivalent is `Normal`.
    pub phase_is_demo: bool,
    pub phase_is_winddown: bool,
    /// t_end of the newest BOOKED cue, if any.
    pub secured_t: Option<f64>,
    /// A soft-commit cue appeared AFTER the newest BOOKED cue — the
    /// conversion family re-arms.
    pub soft_commit_after_secured: bool,
    /// t_end of the newest soft-commit cue, if any — the commitment
    /// converter's arming edge (`coach::convert`).
    pub last_soft_t: Option<f64>,
}

impl DetSignals {
    pub(crate) fn phase(&self) -> CallPhase {
        if self.phase_is_winddown {
            CallPhase::WindDown
        } else if self.phase_is_demo {
            CallPhase::Demo
        } else {
            CallPhase::Normal
        }
    }

    /// Item 4: whether a commit-family ask is redundant right now — a
    /// concrete follow-up was already secured and no NEW soft commitment
    /// has appeared since.
    pub(crate) fn commit_already_secured(&self, t_anchor: f64) -> bool {
        match self.secured_t {
            Some(st) => t_anchor > st && !self.soft_commit_after_secured,
            None => false,
        }
    }
}

/// Whether a guidance card is a commitment-conversion ask (the class a
/// non-Normal phase deliberately admits, and the secured guard governs).
/// Single words match on TOKEN boundaries ("book" must not hit
/// "playbook"); phrases match as substrings.
pub(crate) fn is_conversion_card(text: &str) -> bool {
    // "date" joined for the commit-nudge class ("Get a specific date —
    // 'next Tuesday' or 'Friday'"): the Pass-2.2 starved close's S-09
    // body carried no other cue. Token-bounded, so "data"/"update" don't
    // hit.
    const WORD_CUES: &[&str] = &["book", "schedule", "calendar", "invite", "booking", "date"];
    const PHRASE_CUES: &[&str] = &[
        "next step",
        "follow-up",
        "follow up",
        "minutes next",
        "minutes on",
        "specific day",
        "what day",
        "which day",
        "sign off",
        "intro me",
        "intro us",
        "introduce me",
    ];
    let lower = text.to_lowercase();
    let tokens = crate::coach::suppress::token_set(&lower);
    WORD_CUES.iter().any(|w| tokens.contains(*w))
        || PHRASE_CUES.iter().any(|c| lower.contains(c))
}

/// Voiced seconds (both parties summed) strictly after `t` — the
/// weak-pair revocation's "did the conversation keep going" measure.
fn voiced_secs_after(utterances: &[Utterance], t: f64) -> f64 {
    utterances
        .iter()
        .filter(|u| u.is_final && u.t_end > t)
        .map(|u| u.t_end - u.t_start.max(t))
        .sum()
}

pub(crate) fn det_signals(utterances: &[Utterance]) -> DetSignals {
    let mut latest_t = 0.0f64;
    let mut strong_wrap: Option<f64> = None;
    let mut weak_confirms: Vec<f64> = Vec::new();
    let mut last_demo: Option<f64> = None;
    let mut last_booked: Option<f64> = None;
    let mut last_soft: Option<f64> = None;
    let mut weak_last: [Option<f64>; WEAK_WRAP_GROUPS.len()] = Default::default();

    for u in utterances {
        if !u.is_final {
            continue;
        }
        latest_t = latest_t.max(u.t_end);
        let lower = u.text.to_lowercase();
        if contains_any(&lower, PHASE_WRAP_CUES) {
            strong_wrap = Some(strong_wrap.map_or(u.t_end, |t| t.max(u.t_end)));
        }
        for (gi, group) in WEAK_WRAP_GROUPS.iter().enumerate() {
            if contains_any(&lower, group) {
                // A hit confirms wind-down iff a DIFFERENT group hit inside
                // the pair window (two phrasings of one thought never
                // self-confirm; two distinct closing moves do — including
                // within a single utterance, since earlier groups of this
                // same pass are already recorded).
                // .abs(): dual-channel finalization can interleave slightly
                // out of order; proximity in transcript time is the pairing
                // fact, not list order.
                let paired = weak_last.iter().enumerate().any(|(gj, t)| {
                    gj != gi && t.is_some_and(|t| (u.t_end - t).abs() <= WEAK_WRAP_PAIR_WINDOW_SECS)
                });
                if paired {
                    weak_confirms.push(u.t_end);
                }
                weak_last[gi] = Some(weak_last[gi].map_or(u.t_end, |t| t.max(u.t_end)));
            }
        }
        if demo_cue_arms(&lower) {
            last_demo = Some(last_demo.map_or(u.t_end, |t| t.max(u.t_end)));
        }
        if contains_any(&lower, BOOKED_CUES) || day_time_agreement(&lower) {
            last_booked = Some(last_booked.map_or(u.t_end, |t| t.max(u.t_end)));
        }
        if contains_any(&lower, SOFT_COMMIT_CUES) {
            last_soft = Some(last_soft.map_or(u.t_end, |t| t.max(u.t_end)));
        }
    }

    // A weak-pair confirmation only stands while the call is actually
    // ending: sustained voiced speech after it proves the "closing" was a
    // brush-off ("email me something… we can sync up and circle back"),
    // and a revoked confirmation must stop masking immediately. Strong
    // cues are exempt — an announced hard stop is a fact, not a register.
    let weak_alive = weak_confirms
        .iter()
        .filter(|&&tc| voiced_secs_after(utterances, tc) <= WEAK_WRAP_REVOKE_VOICED_SECS)
        .fold(None::<f64>, |acc, &tc| Some(acc.map_or(tc, |a| a.max(tc))));
    let last_wrap = match (strong_wrap, weak_alive) {
        (Some(s), Some(w)) => Some(s.max(w)),
        (s, w) => s.or(w),
    };

    DetSignals {
        phase_is_winddown: last_wrap.is_some_and(|t| latest_t - t < WINDDOWN_WINDOW_SECS),
        phase_is_demo: last_demo.is_some_and(|t| latest_t - t < DEMO_WINDOW_SECS),
        secured_t: last_booked,
        soft_commit_after_secured: match (last_booked, last_soft) {
            (Some(b), Some(s)) => s > b,
            _ => false,
        },
        last_soft_t: last_soft,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcribe::SpeakerId;

    fn utt(t_start: f64, t_end: f64, speaker: SpeakerId, text: &str) -> Utterance {
        Utterance {
            speaker,
            text: text.into(),
            t_start,
            t_end,
            is_final: true,
            remote_label: None,
        }
    }

    #[test]
    fn winddown_engages_on_wrap_cue_and_expires() {
        let mut utts = vec![
            utt(0.0, 5.0, SpeakerId::Prospect, "so about the pipeline"),
            utt(100.0, 104.0, SpeakerId::Prospect, "I've got a hard stop in a few"),
        ];
        utts.push(utt(160.0, 165.0, SpeakerId::Founder, "quick last question"));
        let s = det_signals(&utts);
        assert_eq!(s.phase(), CallPhase::WindDown, "cue 61s ago is inside the window");

        // The window expires if the call keeps going.
        utts.push(utt(300.0, 305.0, SpeakerId::Prospect, "actually let me explain more"));
        let s = det_signals(&utts);
        assert_eq!(s.phase(), CallPhase::Normal);
    }

    #[test]
    fn demo_engages_on_screen_cues_only_and_winddown_wins() {
        let mut utts = vec![
            utt(0.0, 4.0, SpeakerId::Founder, "let me share my screen real quick"),
            utt(30.0, 36.0, SpeakerId::Founder, "so this dashboard shows the pipeline"),
        ];
        assert_eq!(det_signals(&utts).phase(), CallPhase::Demo);

        // "let me show you" is drift, not a demo — deliberately absent.
        let drift = vec![utt(0.0, 4.0, SpeakerId::Founder, "let me show you what we built")];
        assert_eq!(det_signals(&drift).phase(), CallPhase::Normal);

        // Wind-down outranks a recent demo cue.
        utts.push(utt(60.0, 64.0, SpeakerId::Prospect, "this was great, I need to jump"));
        assert_eq!(det_signals(&utts).phase(), CallPhase::WindDown);
    }

    #[test]
    fn announced_demo_cues_are_inert() {
        // The 2026-07-22 sales dogfood false arm, verbatim: sequencing talk
        // about the demo masked 11 valid fires before anything was shown.
        let announce = vec![utt(29.0, 32.0, SpeakerId::Founder, "I thought before we start the demo,")];
        assert_eq!(det_signals(&announce).phase(), CallPhase::Normal);

        // Offer context (labeled corpus, 1805c660): proposing a demo is not
        // giving one.
        let offer = vec![utt(
            0.0,
            4.0,
            SpeakerId::Founder,
            "I'd love to show you a demo of it. Is there anyone else that",
        )];
        assert_eq!(det_signals(&offer).phase(), CallPhase::Normal);
        let offer = vec![utt(0.0, 4.0, SpeakerId::Founder, "want me to do a quick demo?")];
        assert_eq!(det_signals(&offer).phase(), CallPhase::Normal);

        // Deferral AFTER the cue ("later"-class) is announcement context too.
        let defer = vec![utt(0.0, 4.0, SpeakerId::Founder, "we could do a demo later if useful")];
        assert_eq!(det_signals(&defer).phase(), CallPhase::Normal);

        // A marker far from the cue is NOT its context: the demo mention is
        // the start of the demo, the "before" belongs to another clause.
        let far = vec![utt(
            0.0,
            4.0,
            SpeakerId::Founder,
            "before I forget, remind me about pricing. okay, sharing my screen now",
        )];
        assert_eq!(det_signals(&far).phase(), CallPhase::Demo);

        // The actual start still arms even when an announcement preceded it.
        let mut utts = vec![utt(29.0, 32.0, SpeakerId::Founder, "I thought before we start the demo,")];
        utts.push(utt(120.0, 124.0, SpeakerId::Founder, "okay, can you see my screen?"));
        assert_eq!(det_signals(&utts).phase(), CallPhase::Demo);
    }

    #[test]
    fn announcement_markers_stop_at_sentence_and_clause_boundaries() {
        // An accepted offer followed by the start in the NEXT sentence: the
        // marker belongs to the acceptance, not the cue.
        let start = vec![utt(0.0, 4.0, SpeakerId::Founder, "Sure, happy to. Let me start the demo.")];
        assert_eq!(det_signals(&start).phase(), CallPhase::Demo);

        // Deferral suffixes defer THE CUE, not the next agenda item — and
        // never apply to screen-mechanics narration at all.
        let agenda = vec![utt(
            0.0,
            4.0,
            SpeakerId::Founder,
            "I'll share my screen and after that we'll look at pricing",
        )];
        assert_eq!(det_signals(&agenda).phase(), CallPhase::Demo);
        let talk_agenda = vec![utt(
            0.0,
            4.0,
            SpeakerId::Founder,
            "let's start the demo and after that we can do questions",
        )];
        assert_eq!(det_signals(&talk_agenda).phase(), CallPhase::Demo);
        // Adjacent deferral on a talk cue is still inert.
        let deferred = vec![utt(0.0, 4.0, SpeakerId::Founder, "we could do the demo after the walkthrough")];
        assert_eq!(det_signals(&deferred).phase(), CallPhase::Normal);
    }

    #[test]
    fn weak_wrap_pair_confirms_winddown() {
        // 2026-07-22 sales dogfood closing, verbatim: two distinct weak
        // groups in ONE utterance ("we'll sync" + "circle back").
        let utts = vec![
            utt(0.0, 5.0, SpeakerId::Prospect, "so about the pipeline"),
            utt(300.0, 305.0, SpeakerId::Prospect, "we'll we'll sync, and we can circle back."),
        ];
        assert_eq!(det_signals(&utts).phase(), CallPhase::WindDown);

        // Fundraising dogfood closing: "circle back" + "we'll let you know".
        let utts = vec![
            utt(0.0, 5.0, SpeakerId::Founder, "so our traction this quarter"),
            utt(
                400.0,
                406.0,
                SpeakerId::Prospect,
                "we'll just circle back internally. We'll review your deck, and we'll let you know.",
            ),
        ];
        assert_eq!(det_signals(&utts).phase(), CallPhase::WindDown);

        // Cross-utterance, cross-speaker pairing inside the window
        // (0dfc3584's closing: founder "next steps" + prospect "circle back").
        let utts = vec![
            utt(0.0, 5.0, SpeakerId::Prospect, "so about the pipeline"),
            utt(500.0, 503.0, SpeakerId::Founder, "So what's the concrete next steps? Like,"),
            utt(509.0, 512.0, SpeakerId::Prospect, "circle back internally. We'll, maybe have, a donut"),
        ];
        assert_eq!(det_signals(&utts).phase(), CallPhase::WindDown);
    }

    #[test]
    fn weak_wrap_needs_two_distinct_groups() {
        // A single weak cue is mid-call-plausible and must not mask.
        let single = vec![
            utt(0.0, 5.0, SpeakerId::Prospect, "so about the pipeline"),
            utt(300.0, 304.0, SpeakerId::Prospect, "you circle back too, if you can get, like,"),
        ];
        assert_eq!(det_signals(&single).phase(), CallPhase::Normal);

        // The measured mid-call repeat (e5366b7e, 27s apart): the SAME
        // group twice is one thought rephrased, never a confirmation.
        let repeat = vec![
            utt(0.0, 5.0, SpeakerId::Prospect, "so about the pipeline"),
            utt(1604.0, 1607.0, SpeakerId::Prospect, "Cool. Let me let me circle back, like,"),
            utt(1631.0, 1635.0, SpeakerId::Prospect, "regardless. So let me let me circle back internally and then"),
        ];
        assert_eq!(det_signals(&repeat).phase(), CallPhase::Normal);

        // Distinct groups OUTSIDE the pair window don't confirm either.
        let stale = vec![
            utt(0.0, 5.0, SpeakerId::Prospect, "so about the pipeline"),
            utt(100.0, 104.0, SpeakerId::Prospect, "I'll circle back on that point"),
            utt(300.0, 304.0, SpeakerId::Founder, "okay, so next steps on the integration side"),
        ];
        assert_eq!(det_signals(&stale).phase(), CallPhase::Normal);
    }

    #[test]
    fn weak_pair_brushoff_is_revoked_by_continued_conversation() {
        // 2026-07-23 discovery dogfood, verbatim: the prospect's 3:38
        // brush-off hit THREE distinct weak groups in one utterance
        // ("sync up" + "circle back" + "get back to you"), confirmed a
        // wind-down a quarter into a 15-minute call, masked the coach's
        // best "Stop. Ask…" fires and deferred the pacing timer past the
        // entire ramble that followed.
        let mut utts = vec![
            utt(0.0, 5.0, SpeakerId::Prospect, "so about the pipeline"),
            utt(
                218.0,
                226.0,
                SpeakerId::Prospect,
                "why don't you like email me something and I can review it with the team. We can sync up and and circle back and get back to you.",
            ),
        ];
        // Freshly confirmed, the pair reads as a closing (a real one ends
        // ~20-40s later).
        utts.push(utt(240.0, 244.0, SpeakerId::Founder, "okay, so about next week then"));
        assert_eq!(det_signals(&utts).phase(), CallPhase::WindDown);
        // ...but the founder launches a pitch instead: once sustained
        // voiced speech lands after the "closing", it's refuted and the
        // mask lifts NOW — not after the 150s window.
        let mut t = 250.0;
        while t < 320.0 {
            utts.push(utt(
                t,
                t + 8.0,
                SpeakerId::Founder,
                "so the solution uses software to track the work",
            ));
            t += 10.0;
        }
        assert_eq!(det_signals(&utts).phase(), CallPhase::Normal);
    }

    #[test]
    fn weak_pair_survives_normal_goodbye_chatter() {
        // Real closings carry a tail of goodbyes — well under the
        // revocation budget, the confirmation must hold.
        let utts = vec![
            utt(0.0, 5.0, SpeakerId::Prospect, "so about the pipeline"),
            utt(300.0, 305.0, SpeakerId::Prospect, "we'll we'll sync, and we can circle back."),
            utt(310.0, 322.0, SpeakerId::Founder, "sounds good, thanks so much, this was really helpful"),
            utt(325.0, 340.0, SpeakerId::Prospect, "yeah, likewise, talk soon"),
        ];
        assert_eq!(det_signals(&utts).phase(), CallPhase::WindDown);
    }

    #[test]
    fn appreciate_your_time_close_arms_winddown_and_the_converter() {
        // 2026-07-23 fundraising dogfood, verbatim: the investor's close
        // carried no strong cue in the old lexicon and only ONE weak
        // group — no wind-down, no soft-commit edge, no conversion ask,
        // while the founder literally stalled hoping for one. Now
        // "appreciate your time" + "be in touch" pair as distinct weak
        // groups in the same utterance.
        let utts = vec![
            utt(0.0, 5.0, SpeakerId::Founder, "so our traction this quarter"),
            utt(
                309.0,
                324.0,
                SpeakerId::Prospect,
                "I think that we just need to do a little bit more research into the industry. But we really appreciate your time, and we will be in touch soon.",
            ),
        ];
        let s = det_signals(&utts);
        assert_eq!(s.phase(), CallPhase::WindDown, "weak-pair confirmation");
        assert_eq!(s.last_soft_t, Some(324.0), "'be in touch' arms the converter");
    }

    #[test]
    fn appreciate_your_time_as_opening_pleasantry_never_arms() {
        // Call-OPENING register: a single weak cue with no distinct-group
        // pair must not mask the opening minutes (this is why the cue is
        // weak, not strong — a false strong arm is unrevocable).
        let utts = vec![
            utt(
                2.0,
                8.0,
                SpeakerId::Founder,
                "I know you're busy, so I really appreciate your time today.",
            ),
            utt(12.0, 16.0, SpeakerId::Prospect, "of course, happy to chat"),
        ];
        assert_eq!(det_signals(&utts).phase(), CallPhase::Normal);
    }

    #[test]
    fn hop_off_is_weak_not_strong() {
        // Reported speech about calls must not single-cue a 150s mask.
        let reported = vec![
            utt(0.0, 5.0, SpeakerId::Founder, "tell me about onboarding"),
            utt(60.0, 65.0, SpeakerId::Prospect, "half our users just hop off after the first demo"),
        ];
        assert_eq!(det_signals(&reported).phase(), CallPhase::Normal);

        // The 2026-07-22 press-call closing still arms — "hop off" pairs
        // with "circle back" seven seconds later.
        let closing = vec![
            utt(0.0, 5.0, SpeakerId::Prospect, "so about the pipeline"),
            utt(456.0, 459.0, SpeakerId::Prospect, "Well, why don't we hop off now?"),
            utt(465.0, 467.0, SpeakerId::Prospect, "circle back."),
        ];
        assert_eq!(det_signals(&closing).phase(), CallPhase::WindDown);
    }

    #[test]
    fn take_it_back_to_the_team_is_a_soft_commit_cue() {
        // Pass-2.2 sales close, verbatim: the converter slept through this
        // twice while the user was asking "are you willing to buy it".
        let utts = vec![
            utt(0.0, 5.0, SpeakerId::Founder, "so about the rollout"),
            utt(
                620.0,
                628.0,
                SpeakerId::Prospect,
                "Like I said, let me take this back to the team. I'm not sure.",
            ),
        ];
        assert_eq!(det_signals(&utts).last_soft_t, Some(628.0));
    }

    #[test]
    fn follow_up_conversation_arms_the_converter_but_excusals_do_not() {
        // The 2026-07-24 sales close, verbatim: a next meeting was agreed
        // with only "the end of this month" — no concrete date — and the
        // converter never armed, so the Confirm-next-steps nudge Aylon
        // expected was absent. The follow-up-conversation proposal now
        // arms it, and "end of this month" is not a BOOKED day token so the
        // arm is not disarmed as already-secured.
        for phrase in [
            "i would love to have a follow-up conversation where we scope use cases toward the end of this month",
            "why don't we do a follow up conversation to go deeper",
        ] {
            let utts = vec![utt(600.0, 610.0, SpeakerId::Prospect, phrase)];
            let s = det_signals(&utts);
            assert_eq!(s.last_soft_t, Some(610.0), "'{phrase}' must arm the converter");
            assert!(!s.commit_already_secured(620.0), "'{phrase}' is not a dated booking");
        }
        // The narrowing: bare mid-call excusals must NOT arm — these were
        // the false-positive risk that killed "another meeting"/"later
        // meeting" as cues.
        for phrase in [
            "sorry, i've got another meeting in five minutes so let's wrap",
            "no later meeting works for me this quarter",
        ] {
            let utts = vec![utt(600.0, 610.0, SpeakerId::Prospect, phrase)];
            assert_eq!(det_signals(&utts).last_soft_t, None, "'{phrase}' must not arm");
        }
    }

    #[test]
    fn walk_you_through_a_slideshow_arms_the_demo_and_can_i_is_an_offer() {
        // Pass-2.2: "let me walk you through a slideshow" started a real
        // demo the mask missed (an F-05 fired 30 seconds into it).
        let start = vec![utt(
            0.0,
            4.0,
            SpeakerId::Founder,
            "sure, yeah, let me walk you through a slideshow about our farm",
        )];
        assert_eq!(det_signals(&start).phase(), CallPhase::Demo);
        // ...while "Can I walk you through a demo?" is an OFFER — inert
        // until the walkthrough actually starts.
        let offer = vec![utt(
            0.0,
            4.0,
            SpeakerId::Founder,
            "sure. yeah. can I walk you through a demo? maybe it includes all of that",
        )];
        assert_eq!(det_signals(&offer).phase(), CallPhase::Normal);
    }

    #[test]
    fn secured_commitment_suppresses_until_a_new_soft_commit() {
        let mut utts = vec![
            utt(0.0, 4.0, SpeakerId::Founder, "can we do 15 minutes thursday?"),
            utt(5.0, 9.0, SpeakerId::Prospect, "sure, send me a calendar invite"),
        ];
        let s = det_signals(&utts);
        assert_eq!(s.secured_t, Some(9.0));
        assert!(s.commit_already_secured(30.0), "a later commit ask is redundant");
        assert!(!s.commit_already_secured(5.0), "asks BEFORE the booking are not");

        // A NEW soft commitment after the booking re-arms the family.
        utts.push(utt(60.0, 65.0, SpeakerId::Prospect, "and I'll circle back on the pricing doc"));
        let s = det_signals(&utts);
        assert!(s.soft_commit_after_secured);
        assert!(!s.commit_already_secured(70.0));
    }

    #[test]
    fn booked_lexicon_is_precision_first() {
        // "we're fully booked this quarter" must not read as a booking.
        let utts = vec![utt(0.0, 5.0, SpeakerId::Prospect, "we're fully booked this quarter")];
        assert_eq!(det_signals(&utts).secured_t, None);
        // Neutral scheduling talk about THEIR business doesn't count either.
        let utts = vec![utt(0.0, 5.0, SpeakerId::Prospect, "our scheduling is a mess honestly")];
        assert_eq!(det_signals(&utts).secured_t, None);
    }

    #[test]
    fn day_time_agreement_reads_as_booked() {
        // The one real booking in the 2026-07-22 dogfood calls, verbatim —
        // missed by the invite/calendar lexicon.
        let utts = vec![utt(
            0.0,
            5.0,
            SpeakerId::Founder,
            "Yeah. We can set up a call maybe next Tuesday at five.",
        )];
        assert_eq!(det_signals(&utts).secured_t, Some(5.0));
        let utts = vec![utt(0.0, 4.0, SpeakerId::Prospect, "let's book a time for Thursday then")];
        assert_eq!(det_signals(&utts).secured_t, Some(4.0));
    }

    #[test]
    fn day_time_agreement_rejects_measured_false_positives() {
        // Corpus-measured near-misses that must NOT read as bookings: noun
        // "schedule", habitual plural days, day-of-week routine talk, and
        // vague next-touch phrasing without a scheduling move.
        for text in [
            "my schedule on Tuesday is completely packed",
            "we usually meet on Mondays to review the pipeline",
            "And then Friday afternoons I'm basically locked in pulling the weekly report",
            "we'll talk to you tomorrow then",
            "I think tomorrow, it will be a bit more the things that we're gonna talk about",
            // Habitual routine, singular day — a process, not a booking.
            "we set up a call every Monday to triage the queue",
            // Phrase must sit on token boundaries: "book a" ⊄ "facebook a".
            "we mostly post on facebook a couple times a week, I can check tomorrow",
        ] {
            let utts = vec![utt(0.0, 5.0, SpeakerId::Prospect, text)];
            assert_eq!(det_signals(&utts).secured_t, None, "{text}");
        }
    }
}
